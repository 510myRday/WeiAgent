type OriginalState = { inert: boolean; ariaHidden: string | null };
const stack: HTMLElement[] = [];
const originals = new Map<HTMLElement, OriginalState>();

function restore(node: HTMLElement, original: OriginalState) {
  node.toggleAttribute('inert', original.inert);
  if (original.ariaHidden === null) node.removeAttribute('aria-hidden');
  else node.setAttribute('aria-hidden', original.ariaHidden);
}

function synchronize() {
  const top = stack[stack.length - 1];
  for (const node of Array.from(document.body.children)) {
    if (!(node instanceof HTMLElement)) continue;
    if (!originals.has(node)) originals.set(node, { inert: node.hasAttribute('inert'), ariaHidden: node.getAttribute('aria-hidden') });
    const original = originals.get(node)!;
    if (top && node !== top) { node.setAttribute('inert', ''); node.setAttribute('aria-hidden', 'true'); }
    else restore(node, original);
  }
  if (!top) {
    originals.forEach((original, node) => restore(node, original));
    originals.clear();
  }
}

let originalOverflow = '';

/** Nested confirmations share one background owner, independent of React cleanup order. */
export function registerModal(backdrop: HTMLElement) {
  if (!stack.length) originalOverflow = document.body.style.overflow;
  stack.push(backdrop);
  document.body.style.overflow = 'hidden';
  synchronize();
  return () => {
    const index = stack.indexOf(backdrop);
    if (index >= 0) stack.splice(index, 1);
    synchronize();
    if (!stack.length) document.body.style.overflow = originalOverflow;
  };
}
