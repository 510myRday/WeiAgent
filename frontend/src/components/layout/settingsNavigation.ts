import { Brain, KeyRound, MessageSquare, Network, Server } from 'lucide-react';
import type { SettingsSection } from '../../types';

export const settingsNavigation = [
  { key: 'runtime', summary: 'workspace.runtimeSub', title: 'settings.title', description: 'settings.description', icon: Server },
  { key: 'agent', summary: 'workspace.agentSub', title: 'settings.agentTitle', description: 'settings.agentDescription', icon: Brain },
  { key: 'providers', summary: 'workspace.providersSub', title: 'provider.title', description: 'provider.description', icon: KeyRound },
  { key: 'proxies', summary: 'workspace.proxySub', title: 'ipProxy.title', description: 'ipProxy.description', icon: Network },
  { key: 'channels', summary: 'workspace.channelSub', title: 'channels.title', description: 'channels.navDescription', icon: MessageSquare },
] as const satisfies readonly { key: SettingsSection; summary: string; title: string; description: string; icon: typeof Server }[];
