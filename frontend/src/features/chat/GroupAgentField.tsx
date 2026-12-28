import { useId, useState } from 'react';
import { Pencil, Plus } from 'lucide-react';
import { agentDisplayDescription, agentDisplayName, useAgentList } from '../../components/AgentListItem';
import { AvatarBadge } from '../../components/AvatarPicker';
import { Button, Dialog, SearchInput } from '../../components/ui';
import { useI18n } from '../../i18n';
import type { Agent } from '../../types';

type AgentFieldProps = {
  single: boolean;
  agents: Agent[];
  selected: string[];
  onApply: (ids: string[]) => void;
};

function AgentSummary({ agent }: { agent: Agent }) {
  const { t } = useI18n();
  const description = agentDisplayDescription(agent, t);
  return (
    <>
      <AvatarBadge icon={agent.avatar_icon} color={agent.avatar_color} />
      <span className="group-member-copy">
        <strong>{agentDisplayName(agent, t)}</strong>
        {description && <small title={description}>{description}</small>}
      </span>
    </>
  );
}

export function GroupAgentField({ disabled, ...props }: AgentFieldProps & { disabled: boolean }) {
  const { t } = useI18n();
  const [open, setOpen] = useState(false);
  const headingId = useId();
  const { agents, selected, single } = props;
  const ids = new Set(selected);
  const action = single
    ? t(ids.size ? 'group.changeCoordinator' : 'group.chooseCoordinator')
    : t(ids.size ? 'group.changeMembers' : 'group.chooseMembers');

  return (
    <section className="group-member-field" aria-labelledby={headingId}>
      <div className="group-member-heading">
        <span id={headingId}>
          {single ? t('group.coordinator') : t('group.subagents', { count: ids.size })}
          <span className="required-marker" aria-hidden="true">*</span>
        </span>
        <Button
          variant="ghost"
          size="sm"
          icon={ids.size ? <Pencil size={14} /> : <Plus size={15} />}
          aria-haspopup="dialog"
          disabled={disabled}
          onClick={() => setOpen(true)}
        >
          {action}
        </Button>
      </div>
      {ids.size > 0 && (
        <ul className="group-member-summary">
          {agents.filter((agent) => ids.has(agent.id)).map((agent) => (
            <li className="group-member-row" key={agent.id}><AgentSummary agent={agent} /></li>
          ))}
        </ul>
      )}
      {open && <GroupAgentPicker {...props} onClose={() => setOpen(false)} />}
    </section>
  );
}

// The picker owns unconfirmed edits. Closing it discards them without touching the group draft.
function GroupAgentPicker({ single, agents, selected, onApply, onClose }: AgentFieldProps & { onClose: () => void }) {
  const { t } = useI18n();
  const name = useId();
  const [pending, setPending] = useState(() => new Set(selected));
  const [query, setQuery] = useState('');
  const visible = useAgentList(agents, undefined, query);
  const valid = new Set(agents.map((agent) => agent.id));
  const chosen = [...pending].filter((id) => valid.has(id));
  const title = t(single ? 'group.chooseCoordinator' : 'group.chooseMembers');

  function select(id: string, checked: boolean) {
    if (single) return setPending(new Set([id]));
    setPending((current) => {
      const next = new Set(current);
      if (checked) next.add(id);
      else next.delete(id);
      return next;
    });
  }

  return (
    <Dialog
      open
      title={title}
      onClose={onClose}
      closeLabel={t('common.close')}
      bodyClassName="group-agent-picker"
      footer={<>
        {!single && <span className="group-picker-count">{t('group.subagents', { count: chosen.length })}</span>}
        <Button variant="ghost" onClick={onClose}>{t('common.cancel')}</Button>
        <Button variant="primary" disabled={!chosen.length} onClick={() => { onApply(chosen); onClose(); }}>
          {t('common.confirm')}
        </Button>
      </>}
    >
      <SearchInput placement="content" value={query} onChange={setQuery} placeholder={t('ux.searchAgents')} />
      <div className="group-member-options" role={single ? 'radiogroup' : 'group'} aria-label={title}>
        {visible.map((agent) => (
          <label className="group-member-row" key={agent.id}>
            <AgentSummary agent={agent} />
            <input
              type={single ? 'radio' : 'checkbox'}
              name={single ? name : undefined}
              value={agent.id}
              checked={pending.has(agent.id)}
              onChange={(event) => select(agent.id, event.target.checked)}
            />
          </label>
        ))}
        {!visible.length && <p className="muted centered">{t('ux.noMatches')}</p>}
      </div>
    </Dialog>
  );
}
