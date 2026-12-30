import { lazy, Suspense, type ComponentProps } from 'react';

const Card = lazy(async () => ({ default: (await import('./ToolCallCard')).ToolCallCard }));

export function ToolCallCard(props: ComponentProps<typeof Card>) {
  return (
    <Suspense fallback={null}>
      <Card {...props} />
    </Suspense>
  );
}
