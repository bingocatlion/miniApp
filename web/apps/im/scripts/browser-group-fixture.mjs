/** Opens a group that the real group list has projected. */
export async function openGroup(page, title) {
  const list = page.getByRole('navigation', { name: '会话列表' });
  await list.getByRole('button', { name: title }).click();
  await page.getByRole('heading', { name: title, exact: true }).waitFor();
}

/** Creates a group with a confirmed directory result selected by public username. */
export async function createGroup(page, title, username) {
  await page.getByRole('button', { name: '新建群聊', exact: true }).click();
  const dialog = page.getByRole('dialog', { name: '新建群聊' });
  await dialog.getByLabel('群名称').fill(title);
  const search = dialog.getByRole('searchbox', { name: '搜索群成员' });
  await search.fill(username);
  await search.press('Enter');
  const results = dialog.getByRole('list', { name: '群成员搜索结果' });
  await results.getByRole('button').filter({ hasText: `@${username}` }).click();
  await dialog.getByRole('list', { name: '已选群成员' }).getByText(`@${username}`, { exact: true }).waitFor();
  await dialog.getByRole('button', { name: '创建群聊', exact: true }).click();
  await dialog.waitFor({ state: 'detached' });
  await page.getByRole('heading', { name: title, exact: true }).waitFor();
}

/** Returns the group roster row for an exact public username. */
export function groupMember(dialog, username) {
  const list = dialog.getByRole('list', { name: '当前群成员' });
  return list.getByRole('listitem').filter({ hasText: `@${username}` });
}

/** Opens the current group's authoritative roster. */
export async function openGroupMembers(page) {
  await page.getByRole('button', { name: '群成员', exact: true }).click();
  const dialog = page.getByRole('dialog', { name: '群成员', exact: true });
  await dialog.getByRole('list', { name: '当前群成员' }).waitFor();
  return dialog;
}

/** Confirms the original membership intent only after checking its public username. */
export async function confirmMemberAction(dialog, username) {
  const confirmation = dialog.getByRole('group', { name: '确认群成员操作' });
  await confirmation.getByText(`@${username}`, { exact: true }).waitFor();
  await confirmation.getByRole('button', { name: '确认操作' }).click();
}

/** Invites a public directory result and waits for the committed roster. */
export async function inviteGroupMember(dialog, username) {
  await dialog.getByRole('button', { name: '邀请成员', exact: true }).click();
  const search = dialog.getByRole('searchbox', { name: '搜索要邀请的用户' });
  await search.fill(username);
  await search.press('Enter');
  const results = dialog.getByRole('list', { name: '邀请搜索结果' });
  await results.getByRole('button').filter({ hasText: `@${username}` }).click();
  await confirmMemberAction(dialog, username);
  await groupMember(dialog, username).getByText('成员', { exact: true }).waitFor();
}
