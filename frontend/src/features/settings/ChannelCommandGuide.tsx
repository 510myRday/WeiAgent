import { useId, useState } from 'react';
import { ChevronDown, Copy, SquareTerminal } from 'lucide-react';
import { IconButton, Tabs, useFeedback } from '../../components/ui';
import { useI18n } from '../../i18n';

const groups = [
  { key: 'basic', commands: [
    ['help', '/help · /帮助'], ['shortcuts', '/shortcuts · /快捷指令'],
    ['members', '/members · /成员'], ['mention', '@智能体名 内容'],
  ] },
  { key: 'sessions', commands: [
    ['new', '/new · /新建 [名称]'], ['sessions', '/sessions · /会话列表'],
    ['switch', '/switch · /切换 ID/名称'], ['status', '/status · /状态'], ['compress', '/compress · /压缩'],
  ] },
  { key: 'tasks', commands: [
    ['queue', '/queue · /排队'], ['guide', '/guide · /引导 [内容|#N]'],
    ['remove', '/remove · /删除 #N'], ['stop', '/stop · /停止'],
    ['plan', '/plan · /规划 内容'], ['goal', '/goal · /目标 内容'],
  ] },
  { key: 'inbox', commands: [
    ['task', '/task · /任务 内容'], ['tasks', '/tasks · /任务列表 [视图]'],
    ['done', '/done · /完成 #编号'], ['reopen', '/reopen · /重开 #编号'],
    ['run', '/run · /执行 #编号'],
  ] },
  { key: 'extensions', commands: [
    ['skill', '/skill #编号|名称 内容'], ['mcp', '/mcp #编号|名称 内容'], ['tool', '/tool #编号|名称 内容'],
  ] },
  { key: 'approvals', commands: [
    ['approvals', '/approvals · /待审批'], ['approve', '/approve · /批准 ID'], ['reject', '/reject · /拒绝 ID'],
  ] },
] as const;

export function ChannelCommandGuide() {
  const { t } = useI18n();
  const { toast } = useFeedback();
  const prefix = useId();
  const [active, setActive] = useState<typeof groups[number]['key']>('basic');

  async function copy(command: string) {
    try {
      await navigator.clipboard.writeText(command);
      toast.success(t('notification.copied'));
    } catch {
      toast.error(t('notification.copyFailed'));
    }
  }

  return (
    <details className="form-card channel-guide channel-reference">
      <summary>
        <SquareTerminal size={18} />
        <strong>{t('channels.guideTitle')}</strong>
        <span className="channel-scope-badge">{t('channels.allChannels')}</span>
        <ChevronDown size={16} />
      </summary>
      <Tabs idPrefix={prefix} label={t('channels.guideTitle')} value={active} onChange={setActive}
        items={groups.map(({ key }) => ({ key, label: t(`channels.guide.${key}`), panelId: `${prefix}-panel-${key}` }))} />
      {groups.map(({ key, commands }) => (
        <div key={key} id={`${prefix}-panel-${key}`} role="tabpanel" aria-labelledby={`${prefix}-tab-${key}`} hidden={active !== key}>
          <p className="channel-command-hint">{t(`channels.guide.${key}Hint`)}</p>
          <dl className="channel-command-list">
            {commands.map(([name, syntax]) => {
              const command = name === 'mention' ? '@' : syntax.split(' ')[0];
              return (
                <div key={name}>
                  <dt><code>{syntax}</code></dt>
                  <dd>{t(`channels.commands.${name}`)}</dd>
                  <dd className="channel-command-copy">
                    <IconButton variant="ghost" size="sm" label={`${t('chat.copy')} ${command}`} onClick={() => void copy(command)}>
                      <Copy size={14} />
                    </IconButton>
                  </dd>
                </div>
              );
            })}
          </dl>
        </div>
      ))}
    </details>
  );
}
