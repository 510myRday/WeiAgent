const EMPTY_PROVIDER_ID = '00000000-0000-0000-0000-000000000000';

export function normalizeModelProviderId(providerId: string): string {
  return providerId === EMPTY_PROVIDER_ID ? '' : providerId;
}
