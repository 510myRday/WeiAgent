import '../../styles/configuration.css';
import { useEffect, useMemo, useRef, useState, type MouseEvent } from 'react';
import { createPortal } from 'react-dom';
import { AlertCircle, ArrowLeft, ChevronDown, ChevronRight, Copy, Download, FolderOpen, FolderInput, MoreHorizontal, Pencil, Plus, RefreshCw, Settings, Sparkles, Trash2, FolderPlus, Check, CheckSquare, X, ArrowUp, ArrowDown } from 'lucide-react';

import type { SkillContent, SkillGroupState, SkillImportTask, SkillManifest, SkillSettings } from '../../toolTypes';
import { assignSkillGroup, cleanupSkillOrphans, createSkillGroup, deleteSkill, deleteSkillGroup, importSkill, listIpProxies, listSkillImportTasks, listSkills, pickDirectory, readAgentSkillsConfig, readSkillChanges, readSkillContent, renameSkillGroup, reorderSkillGroupItems, reorderSkillGroups, retrySkillImportTask, updateAgentSkillsConfig, updateSkill, updateSkillSettings } from '../../api';
import type { IpProxy } from '../../types';
import { Menu } from '../../components/ui/Menu';
import { useClipboard } from '../../hooks/useClipboard';
import { pollWhileVisible } from '../../hooks/usePolling';
import { useSessionState } from '../../hooks/useSessionState';
import { useI18n } from '../../i18n';
import { PanelShell } from '../../components/layout';
import { Button, Dialog, EmptyState, FormField, IconButton, ListItem, PaneHeader, SearchInput, useDismissiblePopover, useFeedback, Tabs } from '../../components/ui';
import { ProxyPickerDialog } from '../settings/web-search/ProxyPickerDialog';
import { displayProxyUrl } from '../../utils/proxy';
import { formatBytes } from '../../utils/format';
import { SkillIcon } from './SkillIcon';
import { groupSkills, isBuiltinSkillGroup as isBuiltinGroup } from './skills/groupSkills';
import { displayPath, displaySkillFilePath } from './skills/displayPath';
import { AgentSkillsOverview, SkillConflictDetail, SkillEditor, SkillOrphanDetail, SkillSourceBadge } from './skills/SkillViews';

type SkillsPanelProps = {
  onOpenMain: () => void;
  onBackToList: () => void;
  embedded?: boolean;
  embeddedAgentId?: string;
  onManageSkills?: () => void;
  onOpenIpProxies?: () => void;
};

type ActiveSkill =
  | { kind: 'skill'; name: string }
  | { kind: 'conflict'; name: string }
  | { kind: 'orphan'; name: string };


export function SkillsPanel({ onOpenMain, onBackToList, embedded = false, embeddedAgentId, onManageSkills, onOpenIpProxies }: SkillsPanelProps) {
  const { t } = useI18n();
  const { confirm, toast } = useFeedback();
  const { copy } = useClipboard();
  const [settings, setSettings] = useState<SkillSettings | null>(null);
  const [importTasks, setImportTasks] = useState<SkillImportTask[]>([]);
  const [agentSettings, setAgentSettings] = useState<SkillSettings | null>(null);
  const [activeAgentId, setActiveAgentId] = useState(embeddedAgentId ?? '');
  const [active, setActive] = useSessionState<ActiveSkill | null>(`skill-selection:${embeddedAgentId ?? 'global'}`, null);
  const [filter, setFilter] = useSessionState('skill-filter', '');
  const [loadError, setLoadError] = useState('');
  const [contentError, setContentError] = useState('');
  const [loadRetry, setLoadRetry] = useState(0);
  const [content, setContent] = useState<SkillContent | null>(null);
  const [selectedContentPath, setSelectedContentPath] = useState('SKILL.md');
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState(false);
  const [importOpen, setImportOpen] = useSessionState('skill-importOpen', false);
  const [importMode, setImportMode] = useSessionState<'local' | 'network'>('skill-importMode', 'local');
  const [importLocalPath, setImportLocalPath] = useSessionState('skill-importLocalPath', '');
  const [importNetworkUrl, setImportNetworkUrl] = useSessionState('skill-importNetworkUrl', '');
  const [importProxyId, setImportProxyId] = useSessionState('skill-importProxyId', '');
  const [importGroupId, setImportGroupId] = useSessionState('skill-importGroupId', '');
  const [importProxies, setImportProxies] = useState<IpProxy[]>([]);
  const [importProxiesLoading, setImportProxiesLoading] = useState(false);
  const [importProxyPickerOpen, setImportProxyPickerOpen] = useState(false);
  const [importing, setImporting] = useState(false);
  const [iconOpen, setIconOpen] = useState(false);
  const [iconDraft, setIconDraft] = useState('');
  const [sourceDraft, setSourceDraft] = useState('');
  const [iconProxyDraft, setIconProxyDraft] = useState<string | null>(null);
  const [updateProxyDraft, setUpdateProxyDraft] = useState<string | null>(null);
  const [skillProxies, setSkillProxies] = useState<IpProxy[]>([]);
  const [skillProxiesLoading, setSkillProxiesLoading] = useState(false);
  const [skillProxyPickerOpen, setSkillProxyPickerOpen] = useState<'icon' | 'update' | null>(null);
  const [iconSaving, setIconSaving] = useState(false);
  const [downloadsOpen, setDownloadsOpen] = useState(false);
  const [groupDialog, setGroupDialog] = useState<{ mode: 'create' | 'rename'; group?: SkillGroupState } | null>(null);
  const [moveSkillDialog, setMoveSkillDialog] = useState<{ name: string; groupId: string } | null>(null);
  const [groupDraft, setGroupDraft] = useState('');
  const [groupMenu, setGroupMenu] = useState<string | null>(null);
  const [groupMenuPosition, setGroupMenuPosition] = useState<{ top: number; left: number } | null>(null);
  const [selectedSkills, setSelectedSkills] = useState<string[]>([]);
  const [moveMenuOpen, setMoveMenuOpen] = useState(false);
  const moveMenuRef = useDismissiblePopover<HTMLDivElement>(moveMenuOpen, () => setMoveMenuOpen(false));
  const [collapsedGroups, setCollapsedGroups] = useState<Record<string, boolean>>(() => {
    try { return JSON.parse(localStorage.getItem('weiagent-skills-collapsed-groups') ?? '{}') as Record<string, boolean>; } catch { return {}; }
  });
  const [draggedGroupId, setDraggedGroupId] = useState<string | null>(null);
  const [draggedSkillName, setDraggedSkillName] = useState<string | null>(null);
  const pendingImportTasks = useRef(new Set<string>());
  const skillChangeVersion = useRef(0);

  const visibleSettings = embedded && activeAgentId && agentSettings ? agentSettings : settings;
  const activeSkill = active?.kind === 'skill'
    ? visibleSettings?.defaults.find((item) => item.name === active.name)
    : undefined;
  const skillOrder = useMemo(() => !embedded && activeSkill && !activeSkill.is_builtin
    ? (visibleSettings?.defaults ?? []).filter((item) => item.group_id === activeSkill.group_id).map((item) => item.name)
    : [], [activeSkill, embedded, visibleSettings]);
  const activeIndex = activeSkill ? skillOrder.indexOf(activeSkill.name) : -1;
  const activeConflict = active?.kind === 'conflict'
    ? visibleSettings?.conflicts.find((item) => item.name === active.name)
    : undefined;
  const activeOrphan = active?.kind === 'orphan'
    ? {
        name: active.name,
        exists: visibleSettings?.orphan_skills.includes(active.name) ?? false,
      }
    : undefined;
  const activeDownloadTasks = useMemo(
    () => importTasks.filter((task) => task.status === 'queued' || task.status === 'running' || task.status === 'failed'),
    [importTasks],
  );
  const groupedSkills = useMemo(() => {
    const query = filter.trim().toLocaleLowerCase();
    const skills = (visibleSettings?.defaults ?? []).filter((skill) => !query || `${skill.name} ${skill.description} ${skill.source_skill ?? ''}`.toLocaleLowerCase().includes(query));
    return groupSkills(skills, visibleSettings?.groups ?? []);
  }, [visibleSettings, filter]);

  function collapseKey(group: SkillGroupState | null) { return group?.id ?? 'ungrouped'; }

  function toggleCollapsed(group: SkillGroupState | null) {
    const key = collapseKey(group);
    setCollapsedGroups((current) => {
      const next = { ...current, [key]: !current[key] };
      try { localStorage.setItem('weiagent-skills-collapsed-groups', JSON.stringify(next)); } catch { /* localStorage unavailable */ }
      return next;
    });
  }

  function openCreateGroup() { setGroupDraft(''); setGroupDialog({ mode: 'create' }); }
  function openRenameGroup(group: SkillGroupState) { setGroupDraft(group.name); setGroupDialog({ mode: 'rename', group }); setGroupMenu(null); setGroupMenuPosition(null); }

  function openGroupMenu(event: MouseEvent<HTMLButtonElement>, groupId: string) {
    const rect = event.currentTarget.getBoundingClientRect();
    const menuWidth = 160;
    const menuHeight = 84;
    const left = Math.max(8, Math.min(rect.right - menuWidth, window.innerWidth - menuWidth - 8));
    const top = rect.bottom + menuHeight + 8 <= window.innerHeight ? rect.bottom + 4 : rect.top - menuHeight - 4;
    setGroupMenu(groupMenu === groupId ? null : groupId);
    setGroupMenuPosition(groupMenu === groupId ? null : { top, left });
  }

  useEffect(() => {
    if (!groupMenu) return undefined;
    const closeOnOutsidePointer = (event: PointerEvent) => {
      const target = event.target as HTMLElement | null;
      if (!target?.closest('.skills-group-menu, .skills-group-menu-trigger')) {
        setGroupMenu(null);
        setGroupMenuPosition(null);
      }
    };
    const closeOnEscape = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        setGroupMenu(null);
        setGroupMenuPosition(null);
      }
    };
    const closeOnScroll = () => {
      setGroupMenu(null);
      setGroupMenuPosition(null);
    };
    document.addEventListener('pointerdown', closeOnOutsidePointer, true);
    window.addEventListener('keydown', closeOnEscape);
    window.addEventListener('scroll', closeOnScroll, true);
    return () => {
      document.removeEventListener('pointerdown', closeOnOutsidePointer, true);
      window.removeEventListener('keydown', closeOnEscape);
      window.removeEventListener('scroll', closeOnScroll, true);
    };
  }, [groupMenu]);

  async function saveGroup() {
    const name = groupDraft.trim();
    if (!name) return;
    setBusy(true);
    try {
      const next = groupDialog?.mode === 'create'
        ? await createSkillGroup(name)
        : await renameSkillGroup(groupDialog?.group?.id ?? '', name);
      setSettings(next);
      setGroupDialog(null);
      toast.success(t('skills.groupSaved'));
    } catch (error) { toast.error(error instanceof Error ? error.message : t('skills.groupSaveFailed')); }
    finally { setBusy(false); }
  }

  async function removeGroup(group: SkillGroupState) {
    const accepted = await confirm({ title: t('skills.deleteGroupTitle'), message: t('skills.deleteGroupConfirm', { name: group.name, count: group.skill_count }), confirmLabel: t('common.delete'), tone: 'danger' });
    if (!accepted) return;
    setBusy(true);
    try { setSettings(await deleteSkillGroup(group.id)); setGroupMenu(null); setGroupMenuPosition(null); toast.success(t('skills.groupDeleted')); }
    catch (error) { toast.error(error instanceof Error ? error.message : t('skills.groupDeleteFailed')); }
    finally { setBusy(false); }
  }

  async function moveSkills(groupId: string | null, names = selectedSkills) {
    if (
      !names.length
      || embedded
      || groupId === 'builtin'
      || visibleSettings?.groups.some((group) => group.id === groupId && isBuiltinGroup(group))
    ) return;
    const movableNames = names.filter((name) => !visibleSettings?.defaults.some((skill) => skill.name === name && skill.is_builtin));
    if (!movableNames.length) return;
    setBusy(true);
    try {
      let next = visibleSettings;
      for (const name of movableNames) next = await assignSkillGroup(name, groupId);
      if (embedded) setAgentSettings(next); else setSettings(next);
      setSelectedSkills([]);
      setMoveMenuOpen(false);
      toast.success(t('skills.skillsMoved', { count: movableNames.length }));
    } catch (error) { toast.error(error instanceof Error ? error.message : t('skills.moveFailed')); }
    finally { setBusy(false); }
  }

  function openMoveSkillDialog(skill: SkillManifest) {
    setMoveSkillDialog({ name: skill.name, groupId: skill.group_id ?? '' });
  }

  async function saveMoveSkill() {
    if (!moveSkillDialog) return;
    const skill = visibleSettings?.defaults.find((item) => item.name === moveSkillDialog.name);
    const targetGroup = visibleSettings?.groups.find((group) => group.id === moveSkillDialog.groupId);
    if (embedded || skill?.is_builtin || isBuiltinGroup(targetGroup)) return;
    setBusy(true);
    try {
      const next = await assignSkillGroup(moveSkillDialog.name, moveSkillDialog.groupId || null);
      if (embedded) setAgentSettings(next); else setSettings(next);
      setMoveSkillDialog(null);
      toast.success(t('skills.skillMoved'));
    } catch (error) {
      toast.error(error instanceof Error ? error.message : t('skills.moveFailed'));
    } finally {
      setBusy(false);
    }
  }

  function toggleSkillSelection(name: string) {
    setSelectedSkills((current) => current.includes(name) ? current.filter((item) => item !== name) : [...current, name]);
  }

  async function moveGroup(group: SkillGroupState, direction: -1 | 1) {
    if (busy || embedded || isBuiltinGroup(group) || !settings) return;
    const groups = [...settings.groups].filter((item) => !isBuiltinGroup(item)).sort((a, b) => a.sort_order - b.sort_order);
    const index = groups.findIndex((item) => item.id === group.id);
    const target = index + direction;
    if (target < 0 || target >= groups.length) return;
    [groups[index], groups[target]] = [groups[target], groups[index]];
    setBusy(true);
    try { setSettings(await reorderSkillGroups([...settings.groups.filter(isBuiltinGroup).map((item) => item.id), ...groups.map((item) => item.id)])); }
    catch (error) { toast.error(error instanceof Error ? error.message : t('skills.saveFailed')); }
    finally { setBusy(false); }
  }

  async function moveSkill(direction: -1 | 1) {
    const target = activeIndex + direction;
    if (busy || !activeSkill || activeIndex < 0 || target < 0 || target >= skillOrder.length) return;
    const names = [...skillOrder];
    [names[activeIndex], names[target]] = [names[target], names[activeIndex]];
    setBusy(true);
    try { setSettings(await reorderSkillGroupItems(activeSkill.group_id ?? 'ungrouped', names)); }
    catch (error) { toast.error(error instanceof Error ? error.message : t('skills.saveFailed')); }
    finally { setBusy(false); }
  }

  async function dropGroup(targetId: string) {
    if (!draggedGroupId || draggedGroupId === targetId || embedded || !settings) return;
    const ids = settings.groups.map((group) => group.id);
    if (settings.groups.some((group) => group.id === draggedGroupId && isBuiltinGroup(group)) || settings.groups.some((group) => group.id === targetId && isBuiltinGroup(group))) return;
    const from = ids.indexOf(draggedGroupId);
    const to = ids.indexOf(targetId);
    if (from < 0 || to < 0) return;
    ids.splice(from, 1); ids.splice(to, 0, draggedGroupId);
    setDraggedGroupId(null);
    try { setSettings(await reorderSkillGroups(ids)); } catch (error) { toast.error(error instanceof Error ? error.message : t('skills.saveFailed')); }
  }

  async function dropSkill(groupId: string | null, targetName: string) {
    if (!draggedSkillName || embedded || !visibleSettings) return;
    if (groupId === 'builtin' || visibleSettings.groups.some((group) => group.id === groupId && isBuiltinGroup(group)) || visibleSettings.defaults.some((skill) => skill.name === draggedSkillName && skill.is_builtin)) return;
    const items = visibleSettings.defaults.filter((skill) => skill.group_id === groupId).map((skill) => skill.name).filter((name) => name !== draggedSkillName);
    const targetIndex = items.indexOf(targetName);
    items.splice(Math.max(0, targetIndex), 0, draggedSkillName);
    try {
      let next = await assignSkillGroup(draggedSkillName, groupId);
      next = await reorderSkillGroupItems(groupId ?? 'ungrouped', items);
      setSettings(next);
    } catch (error) { toast.error(error instanceof Error ? error.message : t('skills.saveFailed')); }
    finally { setDraggedSkillName(null); }
  }
  const skillConflicts = visibleSettings?.conflicts ?? [];

  async function loadGlobal() {
    setLoading(true);
    try {
      const next = await listSkills();
      setSettings(next);
      setLoadError('');
      if (!active && next.defaults[0]) setActive({ kind: 'skill', name: next.defaults[0].name });
    } catch (error) {
      setLoadError(error instanceof Error ? error.message : t('skills.loadFailed'));
    } finally {
      setLoading(false);
    }
  }

  // This initial load intentionally runs once when the panel mounts.
  // eslint-disable-next-line react-hooks/exhaustive-deps
  useEffect(() => { void loadGlobal(); }, [loadRetry]);

  useEffect(() => {
    let disposed = false;
    async function pollImportTasks() {
      try {
        const next = await listSkillImportTasks();
        if (disposed) return;
        const disappearedPendingTask = [...pendingImportTasks.current].some(
          (taskId) => !next.some((task) => task.id === taskId),
        );
        const completedPendingTask = [...pendingImportTasks.current].some(
          (taskId) => next.some((task) => task.id === taskId && task.status === 'completed'),
        );
        setImportTasks((current) => JSON.stringify(current) === JSON.stringify(next) ? current : next);
        next.forEach((task) => {
          if (task.status === 'queued' || task.status === 'running') {
            pendingImportTasks.current.add(task.id);
          } else {
            pendingImportTasks.current.delete(task.id);
          }
        });
        if (disappearedPendingTask || completedPendingTask) {
          const refreshed = await listSkills();
          if (!disposed) {
            setSettings(refreshed);
            if (activeSkill?.name) {
              const refreshedContent = await readSkillContent(activeSkill.name);
              if (!disposed) setContent(refreshedContent);
            }
          }
        }
      } catch {
        // The task list is supplementary; the main Skill view remains usable.
      }
    }
    const stopPolling = pollWhileVisible(pollImportTasks, 1200);
    return () => {
      disposed = true;
      stopPolling();
    };
  }, [activeSkill?.name]);

  useEffect(() => {
    if (embeddedAgentId !== undefined) setActiveAgentId(embeddedAgentId);
  }, [embeddedAgentId]);

  useEffect(() => {
    if (!activeAgentId) {
      setAgentSettings(null);
      return;
    }
    let disposed = false;
    void readAgentSkillsConfig(activeAgentId).then((next) => { if (!disposed) { setAgentSettings(next); setLoadError(''); } }).catch((error) => {
      if (!disposed) setLoadError(error instanceof Error ? error.message : t('skills.loadFailed'));
    });
    return () => { disposed = true; };
  }, [activeAgentId, t, loadRetry]);

  useEffect(() => {
    const skillName = activeSkill?.name;
    if (!skillName) {
      setContent(null);
      setSelectedContentPath('SKILL.md');
      return;
    }
    let disposed = false;
    setContent(null);
    setContentError('');
    void readSkillContent(skillName).then((next) => {
      if (disposed) return;
      setContent(next);
      setSelectedContentPath(displaySkillFilePath(next.path || 'SKILL.md', next.cwd));
    }).catch((error) => { if (!disposed) setContentError(error instanceof Error ? error.message : t('skills.loadFailed')); });
    return () => { disposed = true; };
  }, [activeSkill?.name, loadRetry, t]);

  useEffect(() => {
    let disposed = false;
    let polling = false;

    async function pollSkillChanges() {
      if (disposed || polling) return;
      polling = true;
      try {
        const feed = await readSkillChanges(skillChangeVersion.current);
        if (disposed) return;
        skillChangeVersion.current = feed.version;
        if (!feed.events.length) return;

        const listChanged = feed.full_refresh || feed.events.some((event) => event.list_changed);
        const currentChanged = activeSkill?.name
          ? feed.full_refresh || feed.events.some((event) => event.changed_skills.includes(activeSkill.name))
          : false;

        let nextSettings = settings;
        if (listChanged) {
          nextSettings = await listSkills();
          if (disposed) return;
          setSettings(nextSettings);
        }

        const currentManifest = activeSkill?.name
          ? nextSettings?.defaults.find((item) => item.name === activeSkill.name)
          : undefined;
        if (currentChanged && currentManifest) {
          let nextContent: SkillContent;
          try {
            nextContent = await readSkillContent(currentManifest.name, selectedContentPath);
          } catch {
            nextContent = await readSkillContent(currentManifest.name);
          }
          if (disposed) return;
          setContent(nextContent);
          setSelectedContentPath(displaySkillFilePath(nextContent.path || selectedContentPath || 'SKILL.md', nextContent.cwd));
        } else if (activeSkill?.name && !currentManifest) {
          setActive(null);
          setContent(null);
          setSelectedContentPath('SKILL.md');
          onBackToList();
        } else if (active?.kind === 'conflict' && !nextSettings?.conflicts.some((item) => item.name === active.name)) {
          setActive(null);
          onBackToList();
        } else if (active?.kind === 'orphan' && !nextSettings?.orphan_skills.includes(active.name)) {
          setActive(null);
          onBackToList();
        }
      } catch {
        // Automatic refresh is best-effort; the manual refresh remains available.
      } finally {
        polling = false;
      }
    }

    const stopPolling = pollWhileVisible(pollSkillChanges, 1500);
    return () => {
      disposed = true;
      stopPolling();
    };
  }, [active, activeSkill?.name, onBackToList, selectedContentPath, settings, setActive]);

  function selectSkill(name: string) {
    setActive({ kind: 'skill', name });
    onOpenMain();
  }

  function selectConflict(name: string) {
    setActive({ kind: 'conflict', name });
    onOpenMain();
  }

  function selectOrphan(name: string) {
    setActive({ kind: 'orphan', name });
    onOpenMain();
  }

  async function chooseImportDirectory() {
    try {
      const result = await pickDirectory(importLocalPath);
      if (result.path) setImportLocalPath(result.path);
    } catch (error) {
      toast.error(error instanceof Error ? error.message : t('skills.importFailed'));
    }
  }

  async function handleImport() {
    const source = (importMode === 'local' ? importLocalPath : importNetworkUrl).trim();
    if (!source) return;
    setImporting(true);
    try {
      const task = await importSkill(
        source,
        importMode === 'network' ? importProxyId || undefined : undefined,
        importMode,
        importGroupId || undefined,
      );
      setImportTasks((current) => [task, ...current.filter((item) => item.id !== task.id)]);
      pendingImportTasks.current.add(task.id);
      setImportOpen(false);
      setImportMode('local');
      setImportLocalPath('');
      setImportNetworkUrl('');
      setImportProxyId('');
      setImportGroupId('');
      setImportProxyPickerOpen(false);
    } catch (error) {
      toast.error(error instanceof Error ? error.message : t('skills.importFailed'));
    } finally {
      setImporting(false);
    }
  }

  async function toggleAgentSkill(skill: SkillManifest, value: boolean) {
    if (!activeAgentId || !agentSettings || skill.is_builtin) return;
    const skills = agentSettings.overrides.skills.filter((item) => item.name !== skill.name && item.enabled === true);
    if (value) skills.push({ name: skill.name, enabled: true });
    setBusy(true);
    try { setAgentSettings(await updateAgentSkillsConfig(activeAgentId, { skills })); } catch (error) { toast.error(error instanceof Error ? error.message : t('skills.saveFailed')); }
    finally { setBusy(false); }
  }

  async function cleanOrphans() {
    const orphanSkills = settings?.orphan_skills ?? [];
    const accepted = await confirm({
      title: t('skills.cleanOrphansTitle'),
      message: t('skills.cleanOrphansConfirm', {
        skills: orphanSkills.length,
      }),
      description: t('skills.cleanOrphansDescription'),
      confirmLabel: t('skills.cleanOrphans'),
      tone: 'warning',
    });
    if (!accepted) return;
    setBusy(true);
    try { setSettings(await cleanupSkillOrphans()); } catch (error) { toast.error(error instanceof Error ? error.message : t('skills.saveFailed')); }
    finally { setBusy(false); }
  }

  async function openImportDialog() {
    setImportOpen(true);
    setImportProxiesLoading(true);
    try {
      setImportProxies(await listIpProxies());
    } catch {
      setImportProxies([]);
    } finally {
      setImportProxiesLoading(false);
    }
  }

  async function openIconDialog() {
    if (!activeSkill || activeSkill.source_skill) return;
    setIconDraft(activeSkill.icon_url ?? '');
    setSourceDraft(activeSkill.source_url ?? '');
    setIconProxyDraft(activeSkill.icon_proxy_url ?? null);
    setUpdateProxyDraft(activeSkill.update_proxy_url ?? null);
    setIconOpen(true);
    setSkillProxiesLoading(true);
    try {
      setSkillProxies(await listIpProxies());
    } catch {
      setSkillProxies([]);
    } finally {
      setSkillProxiesLoading(false);
    }
  }

  async function retryImport(task: SkillImportTask) {
    try {
      const next = await retrySkillImportTask(task.id);
      setImportTasks((current) => [next, ...current.filter((item) => item.id !== next.id)]);
      pendingImportTasks.current.add(next.id);
    } catch (error) {
      toast.error(error instanceof Error ? error.message : t('skills.importRetryFailed'));
    }
  }

  async function updateActiveSkill() {
    if (!activeSkill || activeSkill.source_skill) return;
    setBusy(true);
    try {
      const savedSettings = await updateSkillSettings(
        activeSkill.name,
        iconDraft.trim() || null,
        sourceDraft.trim() || null,
        iconProxyDraft,
        updateProxyDraft,
      );
      setSettings(savedSettings);
      const task = await updateSkill(activeSkill.name);
      setImportTasks((current) => [task, ...current.filter((item) => item.id !== task.id)]);
      pendingImportTasks.current.add(task.id);
      setIconOpen(false);
      setSkillProxyPickerOpen(null);
      toast.success(t('skills.updateStarted'));
    } catch (error) {
      toast.error(error instanceof Error ? error.message : t('skills.updateFailed'));
    } finally {
      setBusy(false);
    }
  }

  async function saveIcon() {
    if (!activeSkill || activeSkill.source_skill) return;
    setIconSaving(true);
    try {
      setSettings(await updateSkillSettings(
        activeSkill.name,
        iconDraft.trim() || null,
        sourceDraft.trim() || null,
        iconProxyDraft,
        updateProxyDraft,
      ));
      setIconOpen(false);
      setSkillProxyPickerOpen(null);
      toast.success(t('skills.iconSaved'));
    } catch (error) {
      toast.error(error instanceof Error ? error.message : t('skills.iconSaveFailed'));
    } finally {
      setIconSaving(false);
    }
  }

  async function removeActiveSkill() {
    if (!activeSkill) return;
    const name = activeSkill.name;
    const accepted = await confirm({
      title: t('skills.deleteTitle'),
      message: t('skills.deleteConfirm', { name }),
      confirmLabel: t('common.delete'),
      tone: 'danger',
    });
    if (!accepted) return;
    setBusy(true);
    try {
      setSettings(await deleteSkill(name));
      setActive(null);
      setContent(null);
      onBackToList();
      toast.success(t('skills.deleted'));
    } catch (error) {
      toast.error(error instanceof Error ? error.message : t('skills.deleteFailed'));
    } finally {
      setBusy(false);
    }
  }

  const selectedImportProxy = importProxies.find((proxy) => proxy.id === importProxyId) ?? null;
  const selectedIconProxy = skillProxies.find((proxy) => proxy.url === iconProxyDraft) ?? null;
  const selectedUpdateProxy = skillProxies.find((proxy) => proxy.url === updateProxyDraft) ?? null;
  const importValue = importMode === 'local' ? importLocalPath.trim() : importNetworkUrl.trim();

  return (
    <>
      <PanelShell
        className={`tools-panel skills-panel${embedded ? ' skills-embedded' : ''}`}
      sidebar={(
        <div className="context-pane tools-nav">
          <PaneHeader
            className="mobile-pane-header"
            title={t('skills.title')}
            actions={(
              <>
                {activeDownloadTasks.length > 0 ? <IconButton variant="ghost" type="button" label={t('skills.importTasks')} onClick={() => setDownloadsOpen(true)} disabled={busy}>
                  <span className="skills-download-icon" aria-hidden="true">
                    <Download size={18} />
                    <span className="skills-download-icon__badge" />
                  </span>
                </IconButton> : null}
                {!embedded ? (
                  <>
                    <IconButton variant="ghost" label={t('skills.newGroup')} onClick={openCreateGroup} disabled={busy}>
                      <FolderPlus size={17} />
                    </IconButton>
                    <IconButton variant="ghost" label={t('skills.add')} onClick={() => void openImportDialog()} disabled={busy || importing}>
                      <Plus size={18} />
                    </IconButton>
                  </>
                ) : null}
              </>
            )}
          />
          <SearchInput value={filter} onChange={setFilter} placeholder={t('ux.searchSkills')} />
          {loadError ? <div className="page-recovery" role="alert"><span>{loadError}</span><Button onClick={() => setLoadRetry((value) => value + 1)}>{t('common.retry')}</Button></div> : null}
          {selectedSkills.length > 0 && !embedded ? (
            <div className="skills-selection-toolbar">
              <span role="status">{t('skills.selectedCount', { count: selectedSkills.length })}</span>
              <div ref={moveMenuRef} className="skills-move-menu-wrap" onBlur={(event) => {
                if (event.relatedTarget && !event.currentTarget.contains(event.relatedTarget)) setMoveMenuOpen(false);
              }}>
                <Button size="sm" variant="ghost" aria-haspopup="menu" aria-expanded={moveMenuOpen} onClick={() => setMoveMenuOpen((value) => !value)} disabled={busy}>
                  {t('skills.moveToGroup')} <ChevronDown size={14} />
                </Button>
                {moveMenuOpen ? (
                  <Menu className="skills-group-menu skills-move-menu" aria-label={t('skills.moveToGroup')} onClose={() => setMoveMenuOpen(false)}>
                    <button type="button" onClick={() => void moveSkills(null)}><FolderOpen size={14} />{t('skills.ungrouped')}</button>
                    {(settings?.groups ?? []).filter((group) => !isBuiltinGroup(group)).map((group) => (
                      <button key={group.id} type="button" onClick={() => void moveSkills(group.id)}>
                        <FolderOpen size={14} /><span title={group.name}>{group.name}</span>
                      </button>
                    ))}
                  </Menu>
                ) : null}
              </div>
              <IconButton size="sm" variant="ghost" label={t('skills.clearSelection')} onClick={() => setSelectedSkills([])}><X size={15} /></IconButton>
            </div>
          ) : null}
          <div className={`list-stack${selectedSkills.length ? ' is-selecting' : ''}`}>
            {filter.trim() && groupedSkills.every(({ items }) => !items.length) ? <div className="list-empty-action"><p>{t('ux.noMatches')}</p><Button onClick={() => setFilter('')}>{t('ux.clearFilters')}</Button></div> : null}
            {groupedSkills.filter(({ items }) => !filter.trim() || items.length > 0).map(({ group, items }) => {
              const key = collapseKey(group);
              const collapsed = filter.trim() ? false : collapsedGroups[key] ?? false;
              const builtinGroup = isBuiltinGroup(group);
              const groupName = builtinGroup ? t('skills.builtinGroup') : (group?.name ?? t('skills.ungrouped'));
              return (
              <div key={key} className="skills-group-list" onDragOver={(event) => { if (!embedded && !builtinGroup) event.preventDefault(); }} onDrop={() => { if (!embedded && !builtinGroup && draggedSkillName && !items.some((item) => item.name === draggedSkillName)) void moveSkills(group?.id ?? null, [draggedSkillName]); }}>
                <div className="skills-group-heading" draggable={!embedded && Boolean(group) && !builtinGroup} onDragStart={() => { if (group && !builtinGroup) setDraggedGroupId(group.id); }} onDragEnd={() => setDraggedGroupId(null)} onDragOver={(event) => { if (draggedGroupId && group && !builtinGroup) event.preventDefault(); }} onDrop={() => { if (group && !builtinGroup) void dropGroup(group.id); }}>
                  <button type="button" className="skills-group-toggle" onClick={() => toggleCollapsed(group)} aria-expanded={!collapsed} aria-label={`${collapsed ? t('skills.expandGroup') : t('skills.collapseGroup')}: ${groupName}`}>
                    {collapsed ? <ChevronRight size={15} /> : <ChevronDown size={15} />}
                    <FolderOpen size={15} />
                    <span className="skills-group-name" title={groupName}>{groupName}</span>
                    <span className="skills-group-count">{items.length}</span>
                  </button>
                  {!embedded && group && !builtinGroup ? (
                    <>
                      <span className="skills-group-order">
                        <IconButton size="sm" variant="ghost" disabled={busy} label={t('ux.moveUp', { name: group.name })} onClick={() => void moveGroup(group, -1)}><ArrowUp size={14} /></IconButton>
                        <IconButton size="sm" variant="ghost" disabled={busy} label={t('ux.moveDown', { name: group.name })} onClick={() => void moveGroup(group, 1)}><ArrowDown size={14} /></IconButton>
                      </span>
                      <IconButton className="skills-group-menu-trigger" size="sm" variant="ghost" label={t('skills.groupActions')} aria-haspopup="menu" aria-expanded={groupMenu === group.id} onClick={(event) => openGroupMenu(event, group.id)}><MoreHorizontal size={16} /></IconButton>
                    </>
                  ) : null}
                </div>
                {!collapsed ? items.map((skill) => {
                  const selected = selectedSkills.includes(skill.name);
                  return (
                    <div key={skill.name} className={`skills-list-item-row${selected ? ' is-selected' : ''}`}
                      draggable={!embedded && !skill.is_builtin}
                      onDragStart={() => { if (!skill.is_builtin) setDraggedSkillName(skill.name); }}
                      onDragEnd={() => setDraggedSkillName(null)}
                      onDragOver={(event) => { if (!skill.is_builtin && draggedSkillName && draggedSkillName !== skill.name) event.preventDefault(); }}
                      onDrop={() => void dropSkill(group?.id ?? null, skill.name)}
                    >
                      {!embedded && !skill.is_builtin ? (
                        <button type="button" className="skills-select-button" aria-pressed={selected}
                          aria-label={t(selected ? 'skills.deselectSkill' : 'skills.selectSkill', { name: skill.name })}
                          onClick={() => toggleSkillSelection(skill.name)}
                        >
                          <span>{selected && <Check size={12} strokeWidth={3} />}</span>
                        </button>
                      ) : null}
                      <ListItem className="skills-list-item" active={active?.kind === 'skill' && active.name === skill.name}
                        title={skill.name}
                        subtitle={<span className="skills-list-description" title={skill.description}><SkillSourceBadge sourceSkill={skill.source_skill} />{skill.description}</span>}
                        leading={<SkillIcon skillName={skill.name} iconUrl={skill.icon_url} iconProxyUrl={skill.icon_proxy_url} size={18} />}
                        onClick={() => selectSkill(skill.name)}
                      />
                      {!embedded ? (
                        <span className="skills-list-item-actions">
                          <IconButton size="sm" variant="ghost" label={t('skills.moveSkill')} onClick={() => openMoveSkillDialog(skill)} disabled={busy || skill.is_builtin}>
                            <FolderInput size={15} />
                          </IconButton>
                          <IconButton size="sm" variant="ghost" label={t('skills.copyFilePath', { name: skill.name })} onClick={() => void copy(skill.skill_md, t('skills.localPathCopied'))}>
                            <Copy size={15} />
                          </IconButton>
                        </span>
                      ) : null}
                    </div>
                  );
                }) : null}
              </div>
              );
            })}
            {skillConflicts.length > 0 ? (
              <div className="skills-conflict-list">
                <div className="skills-group-heading skills-conflict-heading">
                  <span>{t('skills.conflicts')}</span>
                  <span className="mini-status-badge skills-conflict-badge"><AlertCircle size={11} />{skillConflicts.length}</span>
                </div>
                {skillConflicts.filter((conflict) => !filter.trim() || conflict.name.toLocaleLowerCase().includes(filter.trim().toLocaleLowerCase())).map((conflict) => (
                  <ListItem
                    key={`conflict:${conflict.name}`}
                    className="skills-list-item skills-conflict-item"
                    type="button"
                    active={active?.kind === 'conflict' && active.name === conflict.name}
                    title={<span className="tool-list-title"><span>{conflict.name}</span><span className="mini-status-badge skills-conflict-badge"><AlertCircle size={11} />{t('skills.nameConflict')}</span></span>}
                    subtitle={<span className="skills-list-description">{t('skills.nameConflictCount', { count: conflict.count })}</span>}
                    leading={<AlertCircle size={19} />}
                    onClick={() => selectConflict(conflict.name)}
                  />
                ))}
              </div>
            ) : null}
            {settings && settings.orphan_skills.length > 0 ? (
              <div className="skills-orphan-list">
                <div className="skills-group-heading skills-conflict-heading">
                  <span>{t('skills.orphanCategory')}</span>
                  <span className="mini-status-badge skills-conflict-badge"><AlertCircle size={11} />{settings.orphan_skills.length}</span>
                </div>
                {settings.orphan_skills.filter((name) => !filter.trim() || name.toLocaleLowerCase().includes(filter.trim().toLocaleLowerCase())).map((name) => (
                  <ListItem
                    key={`orphan-skill:${name}`}
                    className="skills-list-item skills-orphan-item"
                    type="button"
                    active={active?.kind === 'orphan' && active.name === name}
                    title={<span className="tool-list-title"><span>{name}</span><span className="mini-status-badge skills-conflict-badge"><AlertCircle size={11} />{t('skills.orphanBadge')}</span></span>}
                    subtitle={<span className="skills-list-description">{settings.conflicts.some((item) => item.name === name) ? t('skills.orphanConflict') : t('skills.orphanMissing')}</span>}
                    leading={<AlertCircle size={19} />}
                    onClick={() => selectOrphan(name)}
                  />
                ))}
              </div>
            ) : null}
            {!loading && settings && !settings.defaults.length && !settings.conflicts.length ? (
              <div className="skills-empty-state">
                <strong>{t('skills.empty')}</strong>
                <Button onClick={() => void openImportDialog()} disabled={busy || importing}>{t('workspace.importSkill')}</Button>
                <span>{t('skills.emptyPath', { path: displayPath(settings.skills_dir) })}</span>
              </div>
            ) : null}
          </div>
        </div>
      )}
      main={(
        <div className="main-pane config-main">
          {loadError && embedded ? <div className="page-recovery" role="alert"><span>{loadError}</span><Button onClick={() => setLoadRetry((value) => value + 1)}>{t('common.retry')}</Button></div> : null}
          {contentError ? <div className="page-recovery" role="alert"><span>{contentError}</span><Button onClick={() => setLoadRetry((value) => value + 1)}>{t('common.retry')}</Button></div> : null}
          {embedded ? (
            <div className="agent-tools-overview skills-agent-overview">
              <div className="agent-tools-overview__header">
                <div>
                  <h3>{t('skills.agentTitle')}</h3>
                  <p>{t('skills.agentDescription')}</p>
                </div>
              </div>
              {visibleSettings && !visibleSettings.defaults.length && onManageSkills ? (
                <EmptyState
                  title={t('workspace.skillsStart')}
                  description={t('workspace.importFrom')}
                  action={<Button onClick={onManageSkills}>{t('workspace.manageSkills')}</Button>}
                />
              ) : <AgentSkillsOverview settings={visibleSettings} busy={busy} onToggle={toggleAgentSkill} />}
            </div>
          ) : (
            <>
              <PaneHeader variant="page" descriptionLines={3} leading={<Button className="main-back-button" variant="ghost" type="button" onClick={onBackToList} icon={<ArrowLeft size={17} />}>{t('common.back')}</Button>} title={activeOrphan ? activeOrphan.name : (activeConflict?.name ?? activeSkill?.name ?? t('skills.title'))} description={activeOrphan ? t('skills.orphanHeaderDescription') : (activeConflict ? t('skills.nameConflictDescription', { name: activeConflict.name, count: activeConflict.count }) : (activeSkill?.description ?? t('skills.description')))} actions={(
                <>
                  {activeSkill && skillOrder.length > 1 ? <>
                    <IconButton variant="ghost" label={t('ux.moveUp', { name: activeSkill.name })} disabled={busy || activeIndex === 0} onClick={() => void moveSkill(-1)}><ArrowUp size={16} /></IconButton>
                    <IconButton variant="ghost" label={t('ux.moveDown', { name: activeSkill.name })} disabled={busy || activeIndex === skillOrder.length - 1} onClick={() => void moveSkill(1)}><ArrowDown size={16} /></IconButton>
                  </> : null}
                  {activeSkill && !activeSkill.is_builtin ? <IconButton variant="default" type="button" label={activeSkill.source_skill ? t('skills.attachedIconInherited') : t('skills.iconSettings')} onClick={openIconDialog} disabled={busy || iconSaving || Boolean(activeSkill.source_skill)}><Settings size={17} /></IconButton> : null}
                  {activeSkill && !activeSkill.is_builtin ? <IconButton variant="danger" type="button" label={t('skills.delete')} onClick={() => void removeActiveSkill()} disabled={busy}><Trash2 size={17} /></IconButton> : null}
                </>
              )} />
              {!loading && !loadError && settings && !activeSkill && !activeConflict && !activeOrphan?.exists && (
                <div className="skills-start">
                  <EmptyState
                    icon={<FolderInput size={28} />}
                    title={t(settings.defaults.length ? 'workspace.chooseSkill' : 'workspace.skillsStart')}
                    description={!settings.defaults.length ? t('workspace.importFrom') : undefined}
                    action={<Button variant="primary" icon={<Plus size={16} />} disabled={busy || importing} onClick={() => void openImportDialog()}>
                      {t('workspace.importSkill')}
                    </Button>}
                  />
                </div>
              )}
              {activeOrphan?.exists ? <SkillOrphanDetail orphan={activeOrphan} onClean={() => void cleanOrphans()} busy={busy} /> : null}
              {activeConflict ? <SkillConflictDetail conflict={activeConflict} /> : null}
              {activeSkill && content ? <SkillEditor skill={activeSkill} content={content} selectedPath={selectedContentPath} onPathChange={setSelectedContentPath} /> : null}
            </>
          )}
        </div>
      )}
      />
      {groupMenu && groupMenuPosition ? createPortal(
        <Menu className="skills-group-menu skills-group-menu--portal" onClose={() => { setGroupMenu(null); setGroupMenuPosition(null); }} style={{ top: groupMenuPosition.top, left: groupMenuPosition.left }}>
          {(() => {
            const group = settings?.groups.find((item) => item.id === groupMenu);
            return (
              <>
                <button role="menuitem" type="button" onClick={() => { if (group) openRenameGroup(group); }}><Pencil size={14} />{t('skills.renameGroup')}</button>
                <button role="menuitem" type="button" className="is-danger" onClick={() => { if (group) void removeGroup(group); }}><Trash2 size={14} />{t('skills.deleteGroup')}</button>
              </>
            );
          })()}
        </Menu>,
        document.body,
      ) : null}
      {groupDialog ? (
        <Dialog
          open
          title={groupDialog.mode === 'create' ? t('skills.newGroup') : t('skills.renameGroup')}
          description={t('skills.groupDialogDescription')}
          icon={<FolderOpen size={21} />}
          closeLabel={t('common.close')}
          onClose={() => { if (!busy) setGroupDialog(null); }}
          size="sm"
          footer={(
            <>
              <Button variant="ghost" type="button" onClick={() => setGroupDialog(null)} disabled={busy}>{t('common.cancel')}</Button>
              <Button variant="primary" type="button" onClick={() => void saveGroup()} disabled={!groupDraft.trim() || busy} icon={<CheckSquare size={15} />}>{t('common.save')}</Button>
            </>
          )}
        >
          <FormField label={t('skills.groupName')} htmlFor="skill-group-name">
            <input id="skill-group-name" type="text" value={groupDraft} onChange={(event) => setGroupDraft(event.target.value)} onKeyDown={(event) => { if (event.key === 'Enter') void saveGroup(); }} maxLength={80} />
          </FormField>
        </Dialog>
      ) : null}
      {moveSkillDialog ? (
        <Dialog
          open
          title={t('skills.moveSkill')}
          description={t('skills.moveSkillDescription', { name: moveSkillDialog.name })}
          icon={<FolderInput size={21} />}
          closeLabel={t('common.close')}
          onClose={() => { if (!busy) setMoveSkillDialog(null); }}
          size="sm"
          footer={(
            <>
              <Button variant="ghost" type="button" onClick={() => setMoveSkillDialog(null)} disabled={busy}>{t('common.cancel')}</Button>
              <Button variant="primary" type="button" onClick={() => void saveMoveSkill()} disabled={busy} icon={<CheckSquare size={15} />}>{t('common.save')}</Button>
            </>
          )}
        >
          <FormField label={t('skills.addToGroup')} htmlFor="skill-move-group">
            <select id="skill-move-group" value={moveSkillDialog.groupId} onChange={(event) => setMoveSkillDialog((current) => current ? { ...current, groupId: event.target.value } : current)} disabled={busy}>
              <option value="">{t('skills.ungrouped')}</option>
              {(settings?.groups ?? []).filter((group) => !isBuiltinGroup(group)).map((group) => <option key={group.id} value={group.id}>{group.name}</option>)}
            </select>
          </FormField>
        </Dialog>
      ) : null}
      {downloadsOpen ? (
        <Dialog
          open={downloadsOpen}
          title={t('skills.importTasks')}
          description={t('skills.importTasksDescription')}
          icon={<Download size={21} />}
          closeLabel={t('common.close')}
          onClose={() => setDownloadsOpen(false)}
          size="md"
          bodyClassName="skills-import-tasks--dialog"
        >
          <div className="skills-import-tasks">
            {activeDownloadTasks.map((task) => (
              <div key={task.id} className={`skills-import-task is-${task.status}`}>
                <div className="skills-import-task__title">
                  <strong>{task.kind === 'network' ? t('skills.networkTab') : t('skills.localTab')}</strong>
                  <span>{task.status === 'failed' ? t('skills.importFailedShort') : t(`skills.importPhase.${task.phase}`, undefined, t('common.unknown'))}</span>
                </div>
                <code title={task.source}>{task.source}</code>
                {task.status === 'queued' || task.status === 'running' ? (
                  <div className="skills-import-task__details">
                    <span>{t('skills.importProgress.files', {
                      done: task.downloaded_files ?? 0,
                      total: task.total_files ?? 0,
                    })}</span>
                    <span>{formatBytes(task.downloaded_bytes ?? 0)}{task.total_bytes ? ` / ${formatBytes(task.total_bytes)}` : ''}</span>
                  </div>
                ) : null}
                {task.current_file ? <div className="skills-import-task__current" title={task.current_file}>{t('skills.importProgress.current', { file: task.current_file })}</div> : null}
                {task.status === 'queued' || task.status === 'running' ? <div className="skills-import-task__progress"><span style={{ width: `${task.progress}%` }} /></div> : null}
                {task.error ? <small>{task.error}</small> : null}
                {task.status === 'failed' ? (
                  <Button variant="secondary" type="button" onClick={() => void retryImport(task)} icon={<RefreshCw size={14} />}>
                    {t('skills.retryImport')}
                  </Button>
                ) : null}
              </div>
            ))}
          </div>
        </Dialog>
      ) : null}
      {iconOpen ? (
        <Dialog
          open={iconOpen}
          busy={iconSaving || busy}
          closeOnBackdrop={false}
          title={t('skills.iconSettings')}
          description={t('skills.iconSettingsDescription')}
          icon={<Settings size={21} />}
          closeLabel={t('common.close')}
          onClose={() => { if (!iconSaving && !busy) setIconOpen(false); }}
          size="sm"
          className="skills-settings-dialog"
          footer={(
            <>
              {sourceDraft.trim() ? (
                <Button
                  variant="secondary"
                  type="button"
                  onClick={() => void updateActiveSkill()}
                  disabled={busy || iconSaving || activeSkill?.is_builtin === true || Boolean(activeSkill?.source_skill)}
                >
                  {t('skills.update')}
                </Button>
              ) : null}
              <Button variant="primary" type="button" onClick={() => void saveIcon()} disabled={iconSaving || busy || Boolean(activeSkill?.source_skill)}>
                {t('common.save')}
              </Button>
            </>
          )}
        >
          <div className="skills-icon-editor">
            <FormField label={t('skills.iconUrlLabel')} htmlFor="skill-icon-url" hint={t('skills.iconUrlHint')}>
              <input
                id="skill-icon-url"
                type="text"
                value={iconDraft}
                placeholder={t('skills.iconUrlPlaceholder')}
                onChange={(event) => setIconDraft(event.target.value)}
                disabled={Boolean(activeSkill?.source_skill) || iconSaving || busy}
              />
            </FormField>
            <FormField label={t('skills.iconProxyLabel')}>
              <button
                type="button"
                className={`web-search-proxy-picker${selectedIconProxy ? '' : ' is-empty'}`}
                onClick={() => setSkillProxyPickerOpen('icon')}
                disabled={Boolean(activeSkill?.source_skill) || iconSaving || busy || skillProxiesLoading}
              >
                <span className="web-search-proxy-picker__copy">
                  {selectedIconProxy ? (
                    <>
                      <strong>{selectedIconProxy.name}</strong>
                      <code>{displayProxyUrl(selectedIconProxy.url)}</code>
                    </>
                  ) : (
                    <span>{t('skills.selectProxy')}</span>
                  )}
                </span>
                <ChevronDown size={17} aria-hidden="true" />
              </button>
            </FormField>
            <FormField label={t('skills.source')} htmlFor="skill-source-url">
              <input
                id="skill-source-url"
                type="text"
                value={sourceDraft}
                placeholder={t('skills.sourcePlaceholder')}
                onChange={(event) => setSourceDraft(event.target.value)}
                disabled={Boolean(activeSkill?.source_skill) || iconSaving || busy}
                spellCheck={false}
              />
            </FormField>
            <FormField label={t('skills.updateProxyLabel')}>
              <button
                type="button"
                className={`web-search-proxy-picker${selectedUpdateProxy ? '' : ' is-empty'}`}
                onClick={() => setSkillProxyPickerOpen('update')}
                disabled={Boolean(activeSkill?.source_skill) || iconSaving || busy || skillProxiesLoading}
              >
                <span className="web-search-proxy-picker__copy">
                  {selectedUpdateProxy ? (
                    <>
                      <strong>{selectedUpdateProxy.name}</strong>
                      <code>{displayProxyUrl(selectedUpdateProxy.url)}</code>
                    </>
                  ) : (
                    <span>{t('skills.selectProxy')}</span>
                  )}
                </span>
                <ChevronDown size={17} aria-hidden="true" />
              </button>
            </FormField>
          </div>
        </Dialog>
      ) : null}
      {!embedded ? (
        <Dialog
          open={importOpen}
          busy={importing}
          closeOnBackdrop={false}
          title={t('skills.importTitle')}
          description={t('skills.importDescription')}
          icon={<FolderOpen size={21} />}
          closeLabel={t('common.close')}
          onClose={() => { if (!importing) setImportOpen(false); }}
          size="sm"
          footer={(
            <>
              <Button variant="ghost" type="button" onClick={() => setImportOpen(false)} disabled={importing}>{t('common.cancel')}</Button>
              <Button variant="primary" type="button" onClick={() => void handleImport()} disabled={!importValue || importing} icon={<Plus size={16} />}>
                {t('skills.import')}
              </Button>
            </>
          )}
        >
          <div className="skills-import-picker">
            <Tabs idPrefix="skills-import" label={t('skills.importModeLabel')} value={importMode} onChange={setImportMode} items={[
              { key: 'local', panelId: 'skills-import-panel', label: t('skills.localTab'), icon: <FolderOpen size={15} /> },
              { key: 'network', panelId: 'skills-import-panel', label: t('skills.networkTab'), icon: <Sparkles size={15} /> },
            ]} />
            {importMode === 'local' ? (
              <div className="skills-import-panel" id="skills-import-panel" role="tabpanel" aria-labelledby={`skills-import-tab-${importMode}`}>
                <label className="form-field">
                  <span>{t('skills.localPathLabel')}</span>
                  <input
                    type="text"
                    value={importLocalPath}
                    onChange={(event) => setImportLocalPath(event.target.value)}
                    placeholder={t('skills.localPathPlaceholder')}
                    disabled={importing}
                  />
                </label>
                <Button variant="secondary" type="button" onClick={() => void chooseImportDirectory()} disabled={importing} icon={<FolderOpen size={16} />}>
                  {t('skills.chooseDirectory')}
                </Button>
                <p>{importLocalPath || t('skills.noLocalPath')}</p>
              </div>
            ) : (
              <div className="skills-import-panel" id="skills-import-panel" role="tabpanel" aria-labelledby={`skills-import-tab-${importMode}`}>
                <label className="form-field">
                  <span>{t('skills.networkUrlLabel')}</span>
                  <input
                    type="url"
                    value={importNetworkUrl}
                    onChange={(event) => setImportNetworkUrl(event.target.value)}
                    placeholder={t('skills.networkUrlPlaceholder')}
                    disabled={importing}
                    spellCheck={false}
                  />
                </label>
                <label className="form-field">
                  <span>{t('skills.proxyLabel')}</span>
                  <button
                    type="button"
                    className={`web-search-proxy-picker${selectedImportProxy ? '' : ' is-empty'}`}
                    onClick={() => setImportProxyPickerOpen(true)}
                    disabled={importing}
                  >
                    <span className="web-search-proxy-picker__copy">
                      {selectedImportProxy ? (
                        <>
                          <strong>{selectedImportProxy.name}</strong>
                          <code>{displayProxyUrl(selectedImportProxy.url)}</code>
                        </>
                      ) : (
                        <span>{t('skills.selectProxy')}</span>
                      )}
                    </span>
                    <ChevronDown size={17} aria-hidden="true" />
                  </button>
                  {selectedImportProxy && (!selectedImportProxy.enabled || selectedImportProxy.status !== 'available') ? (
                    <span className="form-field-hint"><AlertCircle size={14} />{t('skills.proxyUnavailable')}</span>
                  ) : null}
                </label>
                <p>{t('skills.networkHint')}</p>
              </div>
            )}
            <label className="form-field skills-import-group-field">
              <span>{t('skills.addToGroup')}</span>
              <select value={importGroupId} onChange={(event) => setImportGroupId(event.target.value)} disabled={importing}>
                <option value="">{t('skills.ungrouped')}</option>
                {(settings?.groups ?? []).filter((group) => !isBuiltinGroup(group)).map((group) => <option key={group.id} value={group.id}>{group.name}</option>)}
              </select>
            </label>
          </div>
        </Dialog>
      ) : null}
      {importProxyPickerOpen ? (
        <ProxyPickerDialog
          value={selectedImportProxy?.url ?? null}
          ipProxies={importProxies}
          isLoading={importProxiesLoading}
          onSelect={(url) => {
            const selected = url ? importProxies.find((proxy) => proxy.url === url) : null;
            setImportProxyId(selected?.id ?? '');
            setImportProxyPickerOpen(false);
          }}
          onClose={() => setImportProxyPickerOpen(false)}
          onOpenIpProxies={onOpenIpProxies ? () => {
            setImportProxyPickerOpen(false);
            onOpenIpProxies();
          } : undefined}
        />
      ) : null}
      {skillProxyPickerOpen ? (
        <ProxyPickerDialog
          value={skillProxyPickerOpen === 'icon' ? iconProxyDraft : updateProxyDraft}
          ipProxies={skillProxies}
          isLoading={skillProxiesLoading}
          onSelect={(url) => {
            if (skillProxyPickerOpen === 'icon') setIconProxyDraft(url);
            else setUpdateProxyDraft(url);
            setSkillProxyPickerOpen(null);
          }}
          onClose={() => setSkillProxyPickerOpen(null)}
          onOpenIpProxies={onOpenIpProxies ? () => {
            setSkillProxyPickerOpen(null);
            setIconOpen(false);
            onOpenIpProxies();
          } : undefined}
        />
      ) : null}
    </>
  );
}



