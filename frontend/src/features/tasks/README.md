# Task workspace

Tasks opens on Memos. The task sidebar has three collapsible sections, Memos, Manual tasks and Scheduled tasks. Each has independent filters. Selecting a section changes the search scope.

- `MemoFilters` shows All memos, Ungrouped and labels with their counts. The two create actions add a group or a memo. A memo belongs to at most one label. Removing a label moves its contents to Ungrouped.
- Drag a custom label or press Alt+Up/Down to reorder it. All memos and Ungrouped stay at the top. Migration 57 preserves the previous alphabetical order. New groups are appended and renaming keeps the saved position.
- `QuickNotes` uses the existing `/api/quick-notes` resource. It searches full text before pagination and shows previews ordered by edit time. `QuickNoteDialog` reads the full record, checks versions on writes, supports Ctrl/Cmd+Enter and confirms discards and deletes. Migration 56 folds both historical to-do states into ungrouped memos.
- `TasksPanel` keeps manual and scheduled jobs separate from memos. Only executable tasks have run history and schedule controls.
- `TaskDetail` uses a sticky header with persistent save status. New AI tasks and type conversions are explicit drafts. Confirmation writes one complete request. Ordinary edits auto-save. On wide screens task content and AI fields share a row, with schedule fields underneath.
- `TaskScheduleFields` offers Once, Calendar repeat and Fixed interval. Only scheduled tasks have a rule. Both AI types require an executor and can send results to an optional notification channel. Its conversation is persisted on the server. Changing executor resets the selection.
- `useTaskList` refreshes while visible and polls faster during runs. The list includes a compact latest-run summary. AI task details show the latest 10 runs. The down arrow appends 10 older runs at a time using the last visible run ID. Polling refreshes the newest page and preserves expanded history.

Run history aligns status, executor and start time with paired result and conversation actions. On narrow cards the actions share a second row. The result dialog uses the chat Markdown renderer and shows execution errors. For previews at the 4,000-character limit, it looks up the matching assistant reply in the run conversation on demand.

## Behavior contracts

- Fixed intervals accept a local next run time to the second. Only a timing edit sends an explicit `schedule.next_at`. A late run or resume advances to the next future slot on the same cadence.
- Creating or converting an AI task opens the saved detail. Returning to the list restores the relevant type.
- Converting away from a schedule removes its timer and preserves the task ID and run history.
- Running a task manually never advances or consumes a schedule. A claimed one-shot ends when the scheduled run settles, even if it failed. A recurring timer advances at claim. Pausing stops future triggers and leaves a current run alone. Editing a paused schedule keeps it paused.
- Task edits auto-save through the shared debounced serializer, with waiting, saving, saved, failed-retry and invalid states shown in the page header. Successful saves clear the draft; failures keep it and expose retry. Invalid titles are not sent. Polling does not overwrite dirty drafts, and save requests invalidate older poll responses. Drafts also survive return navigation and switching application pages, including executor and instruction edits. Running a task flushes pending edits before the action; a failed save cannot start a run. Run stays disabled until an executor (an agent or a group chat) is selected. The executor dropdown groups options by agents and group chats, saves `executor_agent_id` / `executor_group_id` exclusively, and a started run uses the selected agent or group. Group runs open a group conversation, wait for delegated members to finish, can be cancelled through group stop, and their run history can open the group conversation.
- Task list, summary and run failures have visible recovery paths. Failed history loading cannot masquerade as empty history. Search has a distinct empty state with a clear action.
- List and summary requests discard older responses. Queries own their loaded pages; changing a query resets pagination.
- The source conversation is opened with its owning agent, which can differ from the selected executor.
