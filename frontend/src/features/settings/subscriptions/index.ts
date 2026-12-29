import type { ComponentType } from 'react';
import type { IpProxy, ModelProvider, ModelProviderPayload, ProviderType } from '../../../types';
import { ChatGptSubscriptionPage } from './ChatGptSubscriptionPage';

export type SubscriptionPageProps = {
  provider?: ModelProvider;
  ipProxies: IpProxy[];
  isLoadingIpProxies: boolean;
  onOpenIpProxies: () => void;
  onCreate: (payload: ModelProviderPayload) => Promise<ModelProvider>;
  onUpdate: (id: string, payload: Partial<ModelProviderPayload>) => Promise<ModelProvider>;
};

// Each subscription owns its authorization, account and model management UI.
// API protocols continue to use ProviderEditorForm.
export const subscriptionPages: Partial<Record<ProviderType, ComponentType<SubscriptionPageProps>>> = {
  chatgpt_subscription: ChatGptSubscriptionPage,
};
