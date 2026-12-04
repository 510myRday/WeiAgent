import { createContext, useContext } from 'react';

/** Suspend presentation work in a mounted view without losing drafts or streams. */
export const ViewActivityContext = createContext(true);
export function useViewActive() {
  return useContext(ViewActivityContext);
}
