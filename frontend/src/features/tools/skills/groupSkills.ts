import type { SkillGroupState, SkillManifest } from '../../../toolTypes';

export function isBuiltinSkillGroup(group: SkillGroupState | null | undefined) {
  return Boolean(group?.is_builtin || group?.id === 'builtin');
}

/** One pass over skills, shared by global and agent views; keeps server item order. */
export function groupSkills(skills: SkillManifest[], groups: SkillGroupState[]) {
  const byGroup = new Map<string | null, SkillManifest[]>();
  for (const skill of skills) {
    const key = skill.group_id ?? null;
    const items = byGroup.get(key);
    if (items) items.push(skill); else byGroup.set(key, [skill]);
  }
  const ordered = [...groups].sort((left, right) => {
    const builtinOrder = Number(isBuiltinSkillGroup(right)) - Number(isBuiltinSkillGroup(left));
    return builtinOrder || left.sort_order - right.sort_order;
  });
  const builtin = ordered.filter(isBuiltinSkillGroup);
  const custom = ordered.filter((group) => !isBuiltinSkillGroup(group));
  return [
    ...builtin.map((group) => ({ group: group as SkillGroupState | null, items: byGroup.get(group.id) ?? [] })),
    { group: null, items: byGroup.get(null) ?? [] },
    ...custom.map((group) => ({ group: group as SkillGroupState | null, items: byGroup.get(group.id) ?? [] })),
  ];
}
