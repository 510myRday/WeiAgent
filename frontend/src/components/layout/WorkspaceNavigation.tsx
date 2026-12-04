import { createContext, useContext } from 'react';
import { ArrowLeft } from 'lucide-react';
import { Button } from '../ui/Button';

export const WorkspaceNavigationContext = createContext<{ label: string; onReturn: () => void; destination: string } | null>(null);

/** Contextual return stays in the page header on desktop and mobile. */
export function WorkspaceReturn() {
  const navigation = useContext(WorkspaceNavigationContext);
  return navigation
    ? <Button className="workspace-return" variant="ghost" size="sm" icon={<ArrowLeft size={15} />} onClick={navigation.onReturn}>{navigation.label}</Button>
    : null;
}
