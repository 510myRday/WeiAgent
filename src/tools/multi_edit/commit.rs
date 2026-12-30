use std::{
    fs::{self, Permissions},
    io::{self, Write},
    path::Path,
};

use super::{FileEditChange, FileEditFailure, StagedFileOperation, fsutil};

/// Journal each successful filesystem mutation, including the first half of
/// a cross-filesystem move. Borrow the staged bytes instead of copying them.
struct Mutation<'a> {
    path: &'a Path,
    is_move_source: bool,
    before: Option<&'a [u8]>,
    after: Option<&'a [u8]>,
    permissions: Option<Permissions>,
}

fn verify(path: &Path, expected: Option<&[u8]>) -> Result<Option<Permissions>, String> {
    let conflict = || {
        format!(
            "{} changed since staging; re-read the file before retrying",
            path.display()
        )
    };
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return if expected.is_none() {
                Ok(None)
            } else {
                Err(conflict())
            };
        }
        Err(e) => return Err(format!("failed to verify {}: {e}", path.display())),
    };
    if !metadata.is_file() {
        return Err(format!(
            "refusing to replace non-regular file or symlink: {}",
            path.display()
        ));
    }
    let bytes = expected.ok_or_else(conflict)?;
    if metadata.len() != bytes.len() as u64
        || fs::read(path).map_err(|e| format!("failed to verify {}: {e}", path.display()))? != bytes
    {
        return Err(conflict());
    }
    Ok(Some(metadata.permissions()))
}

fn apply(
    path: &Path,
    before: Option<&[u8]>,
    after: Option<&[u8]>,
    permissions: Option<Permissions>,
) -> Result<Option<Permissions>, String> {
    let Some(bytes) = after else {
        let original = verify(path, before)?;
        fs::remove_file(path).map_err(|e| format!("failed to remove {}: {e}", path.display()))?;
        return Ok(original);
    };
    let parent = path.parent().unwrap_or(Path::new("."));
    let write_error = |e: io::Error| format!("failed to write {}: {e}", path.display());
    if before.is_none() {
        fs::create_dir_all(parent).map_err(write_error)?;
    }
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    if before.is_none() && permissions.is_none() {
        use std::os::unix::fs::PermissionsExt;
        // New files follow the caller's umask, as with std::fs::write.
        builder.permissions(Permissions::from_mode(0o666));
    }
    let mut temp = builder.tempfile_in(parent).map_err(write_error)?;
    temp.write_all(bytes).map_err(write_error)?;
    temp.as_file().sync_all().map_err(write_error)?;

    // Check after the potentially slow write. Never unlink a live destination
    // before replacement, and never overwrite a concurrent creation.
    let original = verify(path, before)?;
    if let Some(mode) = permissions.or_else(|| original.clone()) {
        temp.as_file().set_permissions(mode).map_err(write_error)?;
    }
    if before.is_some() {
        temp.persist(path).map_err(|e| write_error(e.error))?;
    } else {
        temp.persist_noclobber(path)
            .map_err(|e| write_error(e.error))?;
    }
    Ok(original)
}

fn commit_operation<'a>(
    operation: &'a StagedFileOperation,
    journal: &mut Vec<Mutation<'a>>,
) -> Result<FileEditChange, String> {
    let mut record = |path: &'a Path, before: Option<&'a [u8]>, after: Option<&'a [u8]>, mode| {
        let permissions = apply(path, before, after, mode)?;
        journal.push(Mutation {
            path,
            is_move_source: after.is_none()
                && matches!(operation, StagedFileOperation::Move { .. }),
            before,
            after,
            permissions,
        });
        Ok::<_, String>(())
    };
    match operation {
        StagedFileOperation::Update {
            path,
            old_content,
            new_content,
            replacements,
        } => {
            record(path, Some(old_content), Some(new_content), None)?;
            Ok(FileEditChange::Update {
                path: fsutil::display_path(path),
                move_path: None,
                replacements: *replacements,
            })
        }
        StagedFileOperation::Create {
            path,
            content,
            previous_content,
            ..
        } => {
            record(path, previous_content.as_deref(), Some(content), None)?;
            Ok(FileEditChange::Add {
                path: fsutil::display_path(path),
                overwritten: Some(previous_content.is_some()),
            })
        }
        StagedFileOperation::Delete { path, content } => {
            record(path, Some(content), None, None)?;
            Ok(FileEditChange::Delete {
                path: fsutil::display_path(path),
            })
        }
        StagedFileOperation::Move {
            from,
            to,
            content,
            overwritten_content,
        } => {
            let mode = verify(from, Some(content))?;
            record(to, overwritten_content.as_deref(), Some(content), mode)?;
            record(from, Some(content), None, None)?;
            Ok(FileEditChange::Update {
                path: fsutil::display_path(from),
                move_path: Some(fsutil::display_path(to)),
                replacements: 0,
            })
        }
    }
}

fn rollback(journal: &[Mutation<'_>]) -> Vec<String> {
    let mut undo = journal.iter().rev();
    let mut warnings = Vec::new();
    while let Some(change) = undo.next() {
        // Check the post-write snapshot before undoing an external writer's edits.
        if let Err(error) = apply(
            change.path,
            change.after,
            change.before,
            change.permissions.clone(),
        ) {
            warnings.push(format!("rollback failed: {error}"));
            // If restoring a removed source failed, its destination may be
            // the only surviving copy. Leave it in place for recovery.
            if change.is_move_source
                && let Some(destination) = undo.next()
            {
                warnings.push(format!("skipped rollback of move destination {} because the source could not be restored", destination.path.display()));
            }
        }
    }
    warnings
}

pub(super) fn commit(
    staged: &[StagedFileOperation],
    warnings: &mut Vec<String>,
) -> Result<Vec<FileEditChange>, FileEditFailure> {
    let mut journal = Vec::new();
    let mut changes = Vec::with_capacity(staged.len());
    for operation in staged {
        match commit_operation(operation, &mut journal) {
            Ok(change) => changes.push(change),
            Err(error) => {
                let failures = rollback(&journal);
                let message = if journal.is_empty() {
                    error
                } else if failures.is_empty() {
                    format!("{error}; rolled back {} earlier change(s)", journal.len())
                } else {
                    format!(
                        "{error}; {} rollback step(s) failed, files may be partially modified",
                        failures.len()
                    )
                };
                warnings.extend(failures);
                return Err(FileEditFailure {
                    message,
                    warnings: std::mem::take(warnings),
                });
            }
        }
    }
    Ok(changes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_size_external_edit_aborts_and_restores_earlier_changes() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        fs::write(&a, b"old").unwrap();
        fs::write(&b, b"ext").unwrap();
        let staged = [a.clone(), b.clone()].map(|path| StagedFileOperation::Update {
            path,
            old_content: b"old".to_vec(),
            new_content: b"new".to_vec(),
            replacements: 1,
        });
        let err = commit(&staged, &mut vec![]).unwrap_err();
        assert!(err.message.contains("changed since staging"));
        assert!(err.message.contains("rolled back 1"));
        assert_eq!(fs::read(a).unwrap(), b"old");
        assert_eq!(fs::read(b).unwrap(), b"ext");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn concurrent_creation_and_deletion_are_protected() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("file");
        fs::write(&path, b"other").unwrap();
        assert!(apply(&path, None, Some(b"new"), None).is_err());
        assert!(apply(&path, Some(b"old"), None, None).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"other");
        fs::remove_file(&path).unwrap();
        assert!(apply(&path, Some(b"old"), Some(b"new"), None).is_err());
        assert!(!path.exists());
    }

    #[test]
    fn rollback_skips_external_edits_and_continues() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        let staged = [a.clone(), b.clone()].map(|path| StagedFileOperation::Create {
            path,
            content: b"new".to_vec(),
            previous_content: None,
        });
        let mut journal = vec![];
        for op in &staged {
            commit_operation(op, &mut journal).unwrap();
        }
        fs::write(&b, b"user").unwrap();
        let warnings = rollback(&journal);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("changed since staging"));
        assert_eq!(fs::read(b).unwrap(), b"user");
        assert!(!a.exists());
    }

    #[test]
    fn move_journals_destination_independently_of_source_removal() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("src");
        let to = dir.path().join("dst");
        fs::write(&from, b"source").unwrap();
        fs::write(&to, b"target").unwrap();
        let op = StagedFileOperation::Move {
            from: from.clone(),
            to: to.clone(),
            content: b"source".to_vec(),
            overwritten_content: Some(b"target".to_vec()),
        };
        let mut journal = vec![];
        commit_operation(&op, &mut journal).unwrap();
        assert_eq!(journal.len(), 2);
        assert!(!from.exists());
        assert_eq!(fs::read(&to).unwrap(), b"source");
        // Simulate the source still being present when delete failed.
        fs::write(&from, b"external").unwrap();
        assert!(rollback(&journal[..1]).is_empty());
        assert_eq!(fs::read(from).unwrap(), b"external");
        assert_eq!(fs::read(to).unwrap(), b"target");
    }

    #[test]
    fn failed_source_restore_keeps_the_moved_copy() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("src");
        let to = dir.path().join("dst");
        fs::write(&from, b"source").unwrap();
        let op = StagedFileOperation::Move {
            from: from.clone(),
            to: to.clone(),
            content: b"source".to_vec(),
            overwritten_content: None,
        };
        let mut journal = vec![];
        commit_operation(&op, &mut journal).unwrap();
        fs::write(&from, b"external").unwrap();
        let warnings = rollback(&journal);
        assert!(warnings.iter().any(|w| w.contains("skipped rollback")));
        assert_eq!(fs::read(from).unwrap(), b"external");
        assert_eq!(fs::read(to).unwrap(), b"source");
    }

    #[test]
    fn changed_move_destination_leaves_both_files_alone() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("src");
        let to = dir.path().join("dst");
        fs::write(&from, b"source").unwrap();
        fs::write(&to, b"user").unwrap();
        let op = StagedFileOperation::Move {
            from: from.clone(),
            to: to.clone(),
            content: b"source".to_vec(),
            overwritten_content: Some(b"old".to_vec()),
        };
        assert!(commit(&[op], &mut vec![]).is_err());
        assert_eq!(fs::read(from).unwrap(), b"source");
        assert_eq!(fs::read(to).unwrap(), b"user");
    }

    #[cfg(unix)]
    #[test]
    fn replacement_preserves_executable_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("run.sh");
        fs::write(&path, b"old").unwrap();
        fs::set_permissions(&path, Permissions::from_mode(0o750)).unwrap();
        apply(&path, Some(b"old"), Some(b"new"), None).unwrap();
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o750
        );
    }
}
