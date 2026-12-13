import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { createServer } from 'vite';
import { launchTestBrowser } from './browser-test-engine.mjs';
import { createGroup, groupMember, inviteGroupMember, openGroup, openGroupMembers } from './browser-group-fixture.mjs';
import { mediaFixtures, verifyReceivedImagePreview } from './received-media-fixture.mjs';

/** Reads the description actually exposed for the focused control in Chromium. */
async function focusedAccessibilityDescription(devtools) {
  const { root } = await devtools.send('DOM.getDocument');
  const { nodeId } = await devtools.send('DOM.querySelector', { nodeId: root.nodeId, selector: ':focus' });
  const { nodes } = await devtools.send('Accessibility.getPartialAXTree', { nodeId, fetchRelatives: false });
  return nodes[0].description?.value;
}

// The application view and CSS are real. The test supplies only the authenticated SDK port.
const fixture = `
  import React from 'react';
  import { createRoot } from 'react-dom/client';
  import '/src/styles.css';
  import '@astryxdesign/core/reset.css';
  import '@astryxdesign/core/astryx.css';
  import '@astryxdesign/theme-neutral/theme.css';
  import '/src/chat/workspace.css';
  import { PrivateChatWorkspace } from '/src/chat/PrivateChatWorkspace.tsx';
  import { PrivatePeerUnavailableError } from '/src/chat/contracts.ts';
  import { MessageAttachmentCard } from '/src/components/MessageAttachmentCard.tsx';
  import { createPrivateMessagingPort } from '/src/sdk/privateMessaging.ts';
  import { createBrowserMessagePush } from '/src/session/browserMessagePush.ts';
  import { HttpAuthDeviceSessionHost } from '/src/auth/httpAuthDeviceSessionHost.ts';
  import { groupCreationKey } from '/src/chat/groupCreation.ts';
  import { conversationLinkPath, conversationLinkToken } from '/src/chat/conversationLocation.ts';

  const searchMessages = new URL(location.href).searchParams.has('message-search');
  const staleSearchResult = new URL(location.href).searchParams.has('stale-search-result');
  const delayedSearchPage = new URL(location.href).searchParams.has('delayed-search-page');
  const forwardFlow = new URL(location.href).searchParams.has('forward-flow');
  const textEdit = new URL(location.href).searchParams.has('text-edit');
  const retraction = new URL(location.href).searchParams.has('retraction');
  const reactions = new URL(location.href).searchParams.has('reactions');
  const roster = new URL(location.href).searchParams.has('group-roster');
  const groupInfo = new URL(location.href).searchParams.has('group-info');
  const groupNotifications = new URL(location.href).searchParams.has('group-notifications');
  const notificationAddress = new URL(location.href).searchParams.has('notification-address');
  const groupReply = new URL(location.href).searchParams.has('group-reply');
  const groupTyping = new URL(location.href).searchParams.has('group-typing');
  const groupAuthors = new URL(location.href).searchParams.has('group-authors');
  const holdGroupAuthor = new URL(location.href).searchParams.has('hold-group-author');
  const recoverGroupAuthor = new URL(location.href).searchParams.has('recover-group-author');
  const liveAnnouncements = new URL(location.href).searchParams.has('live-announcements');
  const slowHistoryPage = new URL(location.href).searchParams.has('slow-history-page');
  const historyDates = new URL(location.href).searchParams.has('history-dates');
  const historyResume = new URL(location.href).searchParams.has('history-resume');
  const createGroupFixture = new URL(location.href).searchParams.has('create-group');
  const commitGroupFixture = new URL(location.href).searchParams.has('commit-group');
  const scope = { appId: '901', userId: createGroupFixture && sessionStorage.getItem('group-fixture-user') === '43' ? '43' : '41', deviceRef: 'fixture' };
  const searchMatch = { authorId: '42', randomId: '91', sequence: '9007199254740993', text: '较早的关键词', outgoing: false, timestampMs: 900 };
  const expiredSearchMatch = { ...searchMatch, randomId: '92', sequence: '9007199254740994', text: '随后撤回的关键词' };
  const searchBefore = '9007199254741060';
  const finalSearchBefore = '9007199254741025';
  let searchMatchRetracted = false;
  const searchReadReceipts = [];
  const searchRequests = [];
  if (searchMessages) window.searchFixture = {
    reads: searchReadReceipts, requests: searchRequests, retract() { searchMatchRetracted = true; },
  };
  const messages = Array.from({ length: 45 }, (_, index) => ({
    authorId: '42', randomId: String(9007199254740993n + BigInt(index)),
    sequence: searchMessages || forwardFlow || textEdit || retraction || reactions || groupReply || groupNotifications || liveAnnouncements || slowHistoryPage || historyDates || historyResume ? String(9007199254741100n + BigInt(index)) : String(index + 1), text: '消息 ' + (index + 1), outgoing: false,
    timestampMs: 1000 + index,
  }));
  messages.at(-1).reply = { authorId: '42', randomId: messages[7].randomId, quote: { text: '最初的引用片段', offset: 0 } };
  if (historyDates) {
    const midnight = Date.parse('2026-12-05T16:00:00Z');
    for (const [index, message] of messages.entries()) message.timestampMs = midnight + (index - 22) * 60_000;
    messages[22].retracted = true;
  }
  const editReceipts = new Map();
  const editCommands = [];
  const editableMessage = messages.at(-1);
  if (textEdit) {
    Object.assign(editableMessage, { authorId: '41', randomId: '-9007199254740998', outgoing: true, editable: true });
    window.editFixture = {
      commands: editCommands,
      reject(id) { editReceipts.set(id, { state: 'rejected', code: 403 }); },
      confirm(id) { editReceipts.set(id, { state: 'sent', convSeq: '9007199254741145', randomId: '3', pts: '9' }); },
      publish(text) { Object.assign(editableMessage, { edited: true, editRevision: 1, editAsOf: '9007199254741145', text }); },
    };
  }
  const queueTextEdit = textEdit ? createPrivateMessagingPort({}, {
    set_update_listener() {},
    async queueWire2TextEdit(conversation, id, target, text) { editCommands.push({ conversation, id, target, text }); },
  }, () => false).port.queueTextEdit : undefined;
  const groupId = groupNotifications ? '9007199254741191' : '9007199254741190';
  const retractionReceipts = new Map();
  const retractionCommands = [];
  if (retraction) {
    Object.assign(messages.at(-1), { authorId: '41', randomId: '-9007199254740999', outgoing: true });
    window.retractionFixture = {
      commands: retractionCommands,
      reject(id) { retractionReceipts.set(id, { state: 'rejected', code: 403 }); },
      confirm(id) { retractionReceipts.set(id, { state: 'sent', convSeq: '9007199254741146', randomId: '8', pts: '14' }); },
      publish() { Object.assign(messages.at(-1), { retracted: true, text: '消息已撤回' }); },
    };
  }
  const queueRetraction = retraction ? createPrivateMessagingPort({}, {
    set_update_listener() {},
    async queueWire2Retract(conversation, id, target) {
      retractionCommands.push({ conversation, id, target });
      if (retractionCommands.length === 1) throw new Error('local write outcome uncertain');
    },
  }, () => false).port.queueRetraction : undefined;
  const reactionReceipts = new Map();
  const reactionCommands = [];
  if (reactions) window.reactionFixture = {
    commands: reactionCommands,
    reject(id) { reactionReceipts.set(id, { state: 'rejected', code: 404 }); },
    confirm(id) { reactionReceipts.set(id, { state: 'sent', convSeq: '9007199254741147', randomId: '9', pts: '15' }); },
    publish() { Object.assign(messages.at(-1), { reactionAsOf: '9007199254741147', reactions: [{ emoji: '👍', count: 2, chosen: true }] }); },
  };
  const queueReaction = reactions ? createPrivateMessagingPort({}, {
    set_update_listener() {},
    async queueWire2Reaction(conversation, id, target, emoji, remove) { reactionCommands.push({ conversation, id, target, emoji, remove }); },
  }, () => false).port.queueReaction : undefined;
  const bob = { userId: '42', displayName: 'Bob', username: 'bob0000000000042' };
  const rosterInvitee = { userId: '9007199254741994', displayName: 'Carol', username: 'c000000000000012' };
  const unavailableAuthor = '9007199254741995';
  const authorLookups = [];
  let inviteeLookups = 0;
  if (groupAuthors) {
    messages[42].authorId = rosterInvitee.userId;
    messages[43].authorId = unavailableAuthor;
    window.groupAuthorsFixture = {
      authorLookups,
      publish() {
        const sequence = (BigInt(messages.at(-1).sequence) + 1n).toString();
        messages.push({ ...messages[42], sequence, randomId: sequence, reply: undefined, text: '同一作者的后续消息' });
        rosterListener({ kind: 'dialog_updated', peer_type: 2, peer_id_string: groupId });
      },
    };
  }
  const contactRevocation = new URL(location.href).searchParams.has('contact-revocation');
  const heldContactSearch = new URL(location.href).searchParams.has('held-contact-search');
  let holdContactSelection = new URL(location.href).searchParams.has('hold-contact-selection');
  if (heldContactSearch) window.heldContactSearch = [];
  let searchResultRevoked = false;
  const contactDirectory = contactRevocation || heldContactSearch || holdContactSelection ? createPrivateMessagingPort({}, {
    set_update_listener() {},
    async searchImUsers(query) {
      if (heldContactSearch) await new Promise((release) => window.heldContactSearch.push({ query, release }));
      if (query === bob.username) return [bob];
      return query === '同名联系人' ? [rosterInvitee, bob].map((peer) => ({ ...peer, displayName: query })) : [];
    },
    async getImUserProfile(userId) {
      if (userId === rosterInvitee.userId && holdContactSelection) {
        holdContactSelection = false;
        await new Promise((release) => { window.releaseContactSelection = release; });
      }
      if (userId === rosterInvitee.userId && searchResultRevoked) {
        throw { kind: 'CoreError', message: 'API error: 404 - RPC error: 404 - user not found' };
      }
      return userId === rosterInvitee.userId ? rosterInvitee : bob;
    },
  }, () => false).port : undefined;
  if (contactRevocation) window.revokeContactSearchResult = () => { searchResultRevoked = true; };
  let rosterRevision = 9007199254741997n;
  let infoRevision = 9007199254742001n;
  let rosterTitle = '成员验收群';
  let rosterAbout = '';
  let rosterVisible = true;
  let rosterListener;
  let rejectNextRoster = false;
  let holdInitialRoster = new URL(location.href).searchParams.has('group-roster-initial-race');
  const rosterAdmin = holdInitialRoster || new URL(location.href).searchParams.has('group-roster-admin');
  let releaseInitialRoster;
  let callerRole = rosterAdmin ? 'admin' : 'creator';
  let rosterOperation = 65;
  const rosterCalls = [];
  const groupInfoCalls = [];
  let delayGroupInfoReceipt = false;
  let rejectGroupInfoReceipt;
  const groupTypingCalls = [];
  let rosterMembers = [{ userId: '41', role: callerRole }, { userId: '42', role: rosterAdmin ? 'creator' : 'member' }];
  const rosterPort = roster ? createPrivateMessagingPort({}, {
    set_update_listener(listener) { rosterListener = listener; },
    async getConfirmedImScope() { return scope; },
    async getCurrentBasicGroup(id) {
      if (id !== groupId) throw new Error('group lookup lost its exact identity');
      return { appId: scope.appId, callerId: scope.userId, groupId: id, title: rosterTitle };
    },
    async getWire2BasicGroupRoster(id) {
      if (rejectNextRoster) {
        rejectNextRoster = false;
        throw new Error('Temporary roster error');
      }
      const snapshot = { appId: scope.appId, callerId: scope.userId, groupId: id, title: rosterTitle, about: rosterAbout,
        ...(groupInfo && { infoRevision: String(infoRevision), canEditInfo: callerRole !== 'member' }),
        selfRole: callerRole, memberRevision: String(rosterRevision), canInvite: callerRole !== 'member',
        canRemove: callerRole !== 'member', members: rosterMembers };
      if (holdInitialRoster) {
        holdInitialRoster = false;
        await new Promise((resolve) => { releaseInitialRoster = resolve; });
      }
      return snapshot;
    },
    async changeWire2BasicGroupMembership(id, conversation, userId, action) {
      rosterCalls.push({ id, conversation, userId, action });
      const memberRevision = String(rosterRevision + 1n);
      if (commitGroupFixture) window.rosterFixture.publish(action, userId);
      return { state: 'completed', groupId: conversation, changed: true, memberRevision };
    },
    ...(groupTyping && { async setWire2Typing(conversation, active) { groupTypingCalls.push([conversation, active]); } }),
    ...(groupInfo && { async editWire2BasicGroupInfo(id, field, value) {
      if (id !== groupId) throw new Error('group edit lost its exact identity');
      groupInfoCalls.push([id, field, value]);
      if (field === 'title') rosterTitle = value;
      else if (field === 'about') rosterAbout = value;
      else throw new Error('unexpected group metadata field');
      infoRevision++;
      if (delayGroupInfoReceipt) {
        delayGroupInfoReceipt = false;
        await new Promise((_, reject) => { rejectGroupInfoReceipt = reject; });
      }
    } }),
  }, () => false).port : {};
  if (groupInfo) window.groupInfoFixture = {
    calls: groupInfoCalls,
    delayReceipt() { delayGroupInfoReceipt = true; },
    get receiptWaiting() { return !!rejectGroupInfoReceipt; },
    loseReceipt() {
      rejectGroupInfoReceipt(new Error('Confirmation lost after saving metadata'));
      rejectGroupInfoReceipt = undefined;
    },
    publishTitle(value) {
      rosterTitle = value;
      infoRevision++;
      rosterListener({ kind: 'dialog_updated', peer_type: 2, peer_id_string: groupId });
    },
  };
  if (groupTyping) window.groupTypingFixture = {
    calls: groupTypingCalls,
    emit(actor, active, id = groupId) {
      const payload = { kind: 'user_typing', peer_type: 2, peer_id_string: id, actor_user_id: actor, is_typing: active };
      rosterListener({ kind: payload.kind, payloadJson: JSON.stringify(payload) });
    },
  };
  const replyRequests = [];
  if (groupReply) window.groupReplyRequests = replyRequests;
  const groupReplyPort = groupReply ? createPrivateMessagingPort({}, {
    set_update_listener() {},
    getCurrentBasicGroup() {},
    async queueWire2TextReply(conversation, id, target, text) { replyRequests.push({ conversation, id, target, text }); },
  }, () => false).port : {};
  if (roster) window.rosterFixture = {
    calls: rosterCalls,
    get initialReadWaiting() { return typeof releaseInitialRoster === 'function'; },
    releaseInitialRead() {
      releaseInitialRoster?.();
      releaseInitialRoster = undefined;
    },
    revokeOtherGroup() {
      rosterListener({ kind: 'history_invalidated', peer_type: 2, group_id: String(BigInt(groupId) + 1n), reason: 'group_membership_removed' });
    },
    failNextRead() {
      rejectNextRoster = true;
      rosterListener({ kind: 'dialog_updated', peer_type: 2, peer_id_string: groupId });
    },
    setCallerRole(role) {
      callerRole = role;
      rosterRevision++;
      rosterMembers = rosterMembers.map((member) => member.userId === scope.userId ? { ...member, role: callerRole } : member);
      rosterListener({ kind: 'dialog_updated', peer_type: 2, peer_id_string: groupId });
    },
    demoteCaller() {
      this.setCallerRole('member');
      this.releaseInitialRead();
    },
    publish(action, userId) {
      rosterRevision++;
      rosterMembers = action === 'invite' ? [...rosterMembers, { userId, role: 'member' }] : rosterMembers.filter((member) => member.userId !== userId);
      rosterListener({ kind: 'dialog_updated', peer_type: 2, peer_id_string: groupId });
    },
    revoke() { rosterVisible = false; rosterListener({ kind: 'history_invalidated', peer_type: 2, group_id: groupId, reason: 'group_membership_removed' }); },
  };
  if (groupNotifications) {
    const notifications = [];
    window.Notification = class extends EventTarget {
      static permission = 'granted';
      constructor(title) { super(); this.title = title; notifications.push(this); }
      close() { this.closed = true; }
    };
    Object.defineProperty(document, 'visibilityState', { value: 'hidden', configurable: true });
    window.groupNotificationFixture = {
      notifications,
      historyReads: [],
      withdraw() { messages[7] = { ...messages[7], text: '', retracted: true }; },
      async address() {
        const token = await conversationLinkToken(scope.appId, 'chat:' + groupId);
        return conversationLinkPath(token) + '#message=' + messages[7].sequence;
      },
      receive(offset = 0) {
        const sequence = (9007199254741107n + BigInt(offset)).toString();
        const payloadJson = '{"kind":"new_message","message":{"peer_type":2,"from_id_type":1,"is_outgoing":false,'
          + '"app_id":901,"from_id":9007199254740993,"peer_id":' + groupId + ',"message_id":' + sequence + ','
          + '"date":' + Math.floor(Date.now() / 1000) + ',"message_text":"内容保留在聊天内"}}';
        rosterListener({ kind: 'new_message', payloadJson });
      },
    };
  }
  let browserPush;
  if (new URL(location.href).searchParams.has('push-disable-pending')) {
    const subscription = {
      endpoint: 'https://push.example.test/notification-fixture',
      toJSON: () => ({ keys: { p256dh: 'fixture', auth: 'fixture' } }),
      unsubscribe: async () => { window.groupNotificationFixture.unsubscribed = true; return true; },
    };
    const registration = { active: { state: 'activated' }, getNotifications: async () => [],
      pushManager: { subscribe: async () => subscription, getSubscription: async () => subscription } };
    Object.defineProperties(navigator.serviceWorker, {
      register: { value: async () => registration },
      getRegistration: { value: async () => registration },
    });
    browserPush = createBrowserMessagePush(async (operation) => {
      const response = await fetch('/__notice-close-fixture', { method: 'POST', body: JSON.stringify(operation) });
      if (!response.ok) throw new Error('notification request failed');
      return response.json();
    }, async () => ({ deviceKeyRef: 'fixture', expiresAt: '2099-01-01T00:00:00Z' }), () => true,
    JSON.stringify([scope.appId, scope.userId, scope.deviceRef]));
  }
  const groupMember = { userId: '9007199254740994', displayName: '周同事', username: 'a000000000000012' };
  const groupSearch = new URL(location.href).searchParams.has('group-search');
  const groupSearchQuery = '🧪'.repeat(64);
  const groupSearchResults = groupSearch ? [groupMember, rosterInvitee].map((member) => ({ ...member, displayName: '同名联系人' })) : [];
  const groupSearchRequests = [];
  if (groupSearch) window.groupSearchRequests = groupSearchRequests;
  const createdGroup = '9007199254741099';
  const heldCreatedGroup = new URL(location.href).searchParams.has('held-created-group');
  const creationCommands = [];
  if (createGroupFixture) window.creationFixture = creationCommands;
  const creationPort = createGroupFixture ? createPrivateMessagingPort({}, {
    set_update_listener() {},
    async getConfirmedImScope() { return scope; },
    async getCurrentBasicGroup(id) {
      if (heldCreatedGroup && id === createdGroup) {
        await new Promise((release) => { window.releaseCreatedGroup = release; });
      }
      const title = heldCreatedGroup && id === groupId ? rosterTitle : '研发交流';
      return { appId: scope.appId, callerId: scope.userId, groupId: id, title };
    },
    async createWire2BasicGroup(id, title, memberIds) {
      const recorded = JSON.parse(localStorage.getItem(groupCreationKey(scope)));
      creationCommands.push({ id, title, memberIds, recorded });
      if (!commitGroupFixture && !sessionStorage.getItem('group-fixture-attempted')) {
        sessionStorage.setItem('group-fixture-attempted', 'true');
        throw new Error('simulated missing confirmation');
      }
      return { state: 'created', groupId: createdGroup };
    },
  }, () => false).port : {};
  const paginateDialogs = new URL(location.href).searchParams.has('dialog-pages');
  const dialogPageFocus = new URL(location.href).searchParams.has('dialog-page-focus');
  if (dialogPageFocus) window.dialogPagesFixture = { offsets: [] };
  const delayTextSubmission = new URL(location.href).searchParams.has('delay-text-submission');
  const sendAttachments = new URL(location.href).searchParams.has('send-attachments');
  const interruptAttachment = new URL(location.href).searchParams.has('interrupted-attachment');
  const attachmentNotReady = new URL(location.href).searchParams.has('attachment-not-ready');
  const attachmentReceiptFailure = new URL(location.href).searchParams.has('failed-attachment-receipt');
  const attachmentReceiptDelay = new URL(location.href).searchParams.has('delayed-attachment-receipt');
  const controllableReceipt = attachmentReceiptFailure || attachmentReceiptDelay;
  const attachmentRejection = Number(new URL(location.href).searchParams.get('rejected-attachment'));
  const typing = new URL(location.href).searchParams.has('typing');
  const pinDialogs = new URL(location.href).searchParams.has('pin-dialog');
  const pinGroup = new URL(location.href).searchParams.has('pin-group');
  const manualUnread = new URL(location.href).searchParams.has('manual-unread');
  let carolPinned = false;
  let groupPinned = false;
  let bobUnread = false;
  const typingCommands = [];
  let onUpdate;
  const liveTyping = typing ? createPrivateMessagingPort({}, {
    set_update_listener(listener) { onUpdate = listener; },
    async setWire2Typing(conversation, active) { typingCommands.push([conversation, active]); },
  }, () => false).port : {};
  if (typing) window.typingFixture = { emit: (event) => onUpdate(event), commands: typingCommands };
  const forwards = [];
  if (forwardFlow) window.forwardFixture = forwards;
  const queueForward = forwardFlow ? createPrivateMessagingPort({}, {
    set_update_listener() {},
    async queueWire2Forward(conversation, id, source) { forwards.push({ conversation, id, source }); },
  }, () => false).port.queueForward : undefined;
  const messageSearch = searchMessages ? createPrivateMessagingPort({}, {
    set_update_listener() {},
    async searchWire2Messages(conversation, keyword, before, limit) {
      searchRequests.push({ conversation, keyword, before });
      if (conversation !== 'dm:41:42' || keyword !== '关键词' || limit !== 25) throw new Error('invalid search scope');
      if (before === undefined) return { messages: [], nextBefore: searchBefore };
      if (delayedSearchPage && before === searchBefore) {
        if (!window.searchFixture.rejectPage) {
          await new Promise((_resolve, reject) => {
            window.searchFixture.rejectPage = () => reject(new Error('temporary search interruption'));
          });
        }
        return { messages: [], nextBefore: finalSearchBefore };
      }
      if (before !== (delayedSearchPage ? finalSearchBefore : searchBefore)) throw new Error('expected the precise empty-page cursor');
      const hits = staleSearchResult ? [expiredSearchMatch, searchMatch] : [searchMatch];
      return { messages: hits.map((hit) => ({ ref: { conversation, authorUserId: hit.authorId, randomId: hit.randomId },
        convSeq: hit.sequence, sender: { userId: hit.authorId },
        timestampMs: hit.timestampMs, out: false, content: { text: { text: hit.text } } })), nextBefore: null };
    },
  }, () => false).port.searchMessages : undefined;
  const setDialogUnread = manualUnread ? createPrivateMessagingPort({}, {
    set_update_listener() {},
    async setWire2DialogUnread(conversation, unread) {
      if (conversation !== 'dm:41:42') throw new Error('manual unread conversation mismatch');
      bobUnread = unread;
    },
  }, () => false).port.setDialogUnread : undefined;
  let reportConnectivity;
  let reportDialogs;
  const directoryRefresh = new URL(location.href).searchParams.has('directory-refresh');
  let directoryMode;
  if (directoryRefresh) window.directoryRefreshFixture = {
    reads: [],
    unrenderedReads: [],
    hold() { directoryMode = 'waiting'; },
    fail() { directoryMode = 'failed'; this.reject?.(new Error('profile temporarily unavailable')); },
    recover() { directoryMode = 'available'; },
    receive(text) {
      const sequence = String(BigInt(messages.at(-1).sequence) + 1n);
      messages.push({ ...messages[0], sequence, randomId: sequence, text });
      reportDialogs();
      return sequence;
    },
  };
  let delayResumeValidation = false;
  if (historyResume) window.historyResumeFixture = {
    reads: [],
    hold() { delayResumeValidation = true; },
    publish() {
      const sequence = String(BigInt(messages.at(-1).sequence) + 1n);
      messages.push({ ...messages[0], sequence, randomId: sequence, text: '列表期间收到的消息' });
      reportDialogs();
      return sequence;
    },
  };
  const incomingListeners = new Set();
  const chatAccessibility = new URL(location.href).searchParams.has('chat-accessibility');
  const contactPresence = new URL(location.href).searchParams.has('contact-presence');
  const deviceManagement = new URL(location.href).searchParams.has('manage-devices');
  let bobPresence;
  let bobDisplayName = bob.displayName;
  let bobUnreadCount = 0;
  let bobProfileReads = 0;
  let holdBobProfile = false;
  let releaseBobProfile;
  if (contactPresence) window.contactPresenceFixture = {
    set(value) { bobPresence = value; },
    rename(value) { bobDisplayName = value; },
    holdNextRead() { holdBobProfile = true; },
    get readWaiting() { return !!releaseBobProfile; },
    get reads() { return bobProfileReads; },
    releaseRead() { releaseBobProfile?.(); releaseBobProfile = undefined; },
    visibility(visible) {
      Object.defineProperty(document, 'hidden', { configurable: true, value: !visible });
      document.dispatchEvent(new Event('visibilitychange'));
    },
  };
  /** Captures a profile at read time so a delayed response can be older than the next read. */
  async function readBobProfile() {
    ++bobProfileReads;
    const profile = { ...bob, displayName: bobDisplayName, ...(bobPresence && { presence: bobPresence }) };
    if (holdBobProfile) {
      holdBobProfile = false;
      await new Promise((resolve) => { releaseBobProfile = resolve; });
    }
    return profile;
  }
  let carolUnread = chatAccessibility ? 2 : 0;
  if (chatAccessibility) {
    window.chatAccessibilityFixture = {
      connect: (connected) => reportConnectivity(connected),
      unread(count) { carolUnread = count; reportDialogs(); },
    };
  }
  if (liveAnnouncements) window.liveAnnouncementFixture = {
    get subscribers() { return incomingListeners.size; },
    unread(count) { bobUnreadCount = count; reportDialogs(); },
    publish(...notices) {
      for (const notice of notices) {
        const incoming = { kind: 'private', appId: scope.appId, id: '42', authorId: '42',
          sentAt: Date.now(), ...notice };
        for (const listener of incomingListeners) listener(incoming);
      }
    },
  };
  const attachmentReceipts = new Map();
  const attachments = new Map();
  const groupFileRevocation = new URL(location.href).searchParams.has('group-file-revoke');
  let groupFileDenied = false;
  if (groupFileRevocation) window.groupAttachmentFixture = { setDenied(value) { groupFileDenied = value; } };
  const observedAttachmentSends = { uploads: [], submissions: [], receiptLookups: 0 };
  let releaseAttachmentReceipt;
  const pendingAttachmentReceipt = attachmentReceiptDelay ? new Promise((resolve) => { releaseAttachmentReceipt = resolve; }) : null;
  if (interruptAttachment || attachmentRejection || controllableReceipt || attachmentNotReady) {
    window.attachmentSendFixture = observedAttachmentSends;
  }
  const commitAttachment = (id, caption) => {
    if (attachmentReceipts.has(id)) return;
    const { bytes, name } = attachments.get(id);
    const sequence = String(messages.length + 1);
    messages.push({
      authorId: '41', randomId: sequence, sequence, text: caption, outgoing: true, timestampMs: Date.now(),
      attachment: { kind: 'file', fileId: id, fileName: name, mimeType: 'application/octet-stream', sizeBytes: String(bytes.length) },
    });
    attachmentReceipts.set(id, { state: 'sent', convSeq: sequence, randomId: sequence, pts: sequence });
  };
  let delayAttachmentRead = new URL(location.href).searchParams.has('delayed-preview');
  const setAttachment = (message, fileId, kind, fileName, mimeType, bytes) => {
    attachments.set(fileId, bytes);
    message.attachment = { fileId, kind, fileName, mimeType, sizeBytes: String(bytes.byteLength) };
  };
  if (new URL(location.href).searchParams.has('playback-attachments')) {
    window.seedPlaybackAttachments = (files) => {
      for (const [index, file] of files.entries()) {
        const bytes = Uint8Array.from(atob(file.bytes), (character) => character.charCodeAt(0));
        setAttachment(messages.at(-2 + index), '7f68b841-9d19-4773-8dd3-d2117967f4e' + index,
          file.kind, file.filename, file.mime_type, bytes);
      }
    };
  }
  const rangePlayback = new URL(location.href).searchParams.has('range-playback');
  if (rangePlayback) {
    const dataBytes = 2 * 1024 * 1024;
    const wav = new Uint8Array(44 + dataBytes);
    const header = new DataView(wav.buffer);
    for (const [offset, tag] of [[0, 'RIFF'], [8, 'WAVEfmt '], [36, 'data']]) {
      wav.set(new TextEncoder().encode(tag), offset);
    }
    header.setUint32(4, 36 + dataBytes, true);
    header.setUint32(16, 16, true);
    header.setUint16(20, 1, true); // PCM
    header.setUint16(22, 1, true); // Mono
    header.setUint32(24, 8000, true);
    header.setUint32(28, 8000, true);
    header.setUint16(32, 1, true);
    header.setUint16(34, 8, true);
    header.setUint32(40, dataBytes, true);
    for (let index = 44; index < wav.length; index++) wav[index] = index % 31 + 112;
    setAttachment(messages.at(-1), '7f68b841-9d19-4773-8dd3-d2117967f4ea', 'audio', '长音频.wav', 'audio/wav', wav);
    window.rangePlaybackFixture = { size: wav.length, wholeReads: 0, ranges: [], aborted: [] };
  }
  if (new URL(location.href).searchParams.has('attachments')) {
    const canvas = document.createElement('canvas');
    canvas.width = 12; canvas.height = 8;
    canvas.getContext('2d').fillRect(0, 0, 12, 8);
    const image = await new Promise((resolve) => canvas.toBlob(resolve));
    const photoBytes = new Uint8Array(await image.arrayBuffer());
    window.photoAttachmentBytes = Array.from(photoBytes);
    const htmlBytes = new TextEncoder().encode('<html><script>window.attachmentExecuted = true</script></html>');
    setAttachment(messages.at(-2), '7f68b841-9d19-4773-8dd3-d2117967f4e9', 'photo', '样图.png', 'image/png', photoBytes);
    setAttachment(messages.at(-1), '7f68b841-9d19-4773-8dd3-d2117967f4ea', 'file', '原始文件.html', 'text/html', htmlBytes);
  }
  const port = {
    async searchUsers(query) {
      if (groupSearch) {
        groupSearchRequests.push(query);
        return query === groupSearchQuery ? groupSearchResults : [];
      }
      if (roster && query === rosterInvitee.username) return [rosterInvitee];
      if (createGroupFixture && query === groupMember.username) return [groupMember];
      return query === bob.displayName ? [bob] : [];
    },
    verifyPeer: async (userId) => groupSearchResults.find((member) => member.userId === userId) ??
      (userId === rosterInvitee.userId ? rosterInvitee : userId === groupMember.userId ? groupMember : userId === bob.userId ? readBobProfile() : { userId, displayName: userId === '43' ? 'Carol' : 'Alice',
        ...(forwardFlow && userId === '43' && { username: 'carol00000000043' }) }),
    ...(directoryRefresh && { async verifyPeer(userId) {
      if (userId === '42') return readBobProfile();
      if (userId !== '43') throw new Error('unexpected directory peer');
      if (directoryMode === 'waiting') await new Promise((_resolve, reject) => { window.directoryRefreshFixture.reject = reject; });
      if (directoryMode === 'failed') throw new Error('profile temporarily unavailable');
      return { userId, displayName: 'Carol' };
    } }),
    ...(groupAuthors && { async verifyPeer(userId) {
      authorLookups.push(userId);
      if (userId === unavailableAuthor) throw new PrivatePeerUnavailableError();
      if (recoverGroupAuthor && userId === rosterInvitee.userId && ++inviteeLookups === 1) throw new Error('temporary profile error');
      if (holdGroupAuthor && userId === rosterInvitee.userId) {
        if (++inviteeLookups === 1) {
          await new Promise((resolve) => { window.groupAuthorsFixture.release = resolve; });
          return { ...rosterInvitee, displayName: '上次进入时的昵称' };
        }
        return { ...rosterInvitee, displayName: '再次进入时的昵称' };
      }
      if (userId === bob.userId || userId === rosterInvitee.userId) {
        const profile = userId === bob.userId ? bob : rosterInvitee;
        return { ...profile, displayName: '同名成员' };
      }
      return { userId, displayName: 'Alice' };
    } }),
    ...(contactDirectory && { searchUsers: contactDirectory.searchUsers, verifyPeer: contactDirectory.verifyPeer }),
    getDialogs: async (offset) => {
      if (pinGroup) {
        const positions = { topSequence: '0', readInbox: '0', readOutbox: '0', unread: 0 };
        return { dialogs: [{ peerId: '42', ...positions, pinRank: 2 },
          ...(rosterVisible ? [{ groupId, ...positions, ...(groupPinned && { pinRank: 3 }) }] : [])], nextOffset: null };
      }
      if (roster && !rosterVisible) return { dialogs: [], nextOffset: null };
      if (retraction || reactions || roster) return { dialogs: [{ groupId, topSequence: messages.at(-1).sequence,
        readInbox: '0', readOutbox: '0', unread: 0 }], nextOffset: null };
      if (paginateDialogs && offset === 0) return { dialogs: [], nextOffset: 73 };
      if (dialogPageFocus) {
        if (offset !== 73 && offset !== 81) throw new Error('expected the exact keyboard pagination offset');
        const fixture = window.dialogPagesFixture;
        fixture.offsets.push(offset);
        await new Promise((resolve, reject) => { fixture.finish = resolve; fixture.reject = reject; });
        if (offset === 73) return { dialogs: [{ peerId: '43', topSequence: '0', readInbox: '0', readOutbox: '0', unread: 0 }], nextOffset: 81 };
      } else if (paginateDialogs && offset !== 73) throw new Error('expected the exact conversation offset');
      // The announcement fixture's unread arrivals are newer than the loaded history.
      const topSequence = liveAnnouncements ? String(BigInt(messages.at(-1).sequence) + BigInt(bobUnreadCount))
        : slowHistoryPage || historyDates || historyResume ? messages.at(-1).sequence : '45';
      const dialogs = [{ peerId: '42', topSequence, readInbox: '0', readOutbox: '0', unread: bobUnreadCount,
        ...(bobUnread && { unreadMark: true }) }];
      if (directoryRefresh && directoryMode) {
        dialogs[0].unread = 1;
        dialogs.push({ peerId: '43', topSequence: '1', readInbox: '0', readOutbox: '0', unread: 1 });
      }
      if (pinDialogs || forwardFlow || chatAccessibility || interruptAttachment) dialogs.push({
        peerId: '43', topSequence: '0', readInbox: '0', readOutbox: '0', unread: carolUnread,
        ...(carolPinned && { pinRank: 3 }),
      });
      return { dialogs, nextOffset: null };
    },
    getHistory: async (conversation, query) => {
      if (pinGroup) return { messages: [], topSequence: '0' };
      if (conversation === 'dm:41:43' || conversation === 'chat:' + createdGroup) return { messages: [], topSequence: '0' };
      if (historyResume) {
        const topSequence = messages.at(-1).sequence;
        if (query.before) {
          if (query.before !== messages[0].sequence) throw new Error('unexpected earlier position when returning to the conversation');
          const earlier = Array.from({ length: 24 }, (_, index) => {
            const sequence = String(9007199254741076n + BigInt(index));
            return { ...messages[0], sequence, randomId: sequence, text: '较早的消息 ' + (index + 1) };
          });
          return { messages: earlier, topSequence };
        }
        if (delayResumeValidation) {
          delayResumeValidation = false;
          await new Promise((resolve, reject) => {
            window.historyResumeFixture.finish = resolve;
            window.historyResumeFixture.deny = () => reject({ kind: 'GroupUnavailable' });
          });
        }
        return { messages, topSequence };
      }
      if (historyDates && query.before) {
        return { messages: [
          { ...searchMatch, text: '前一天的历史', timestampMs: Date.parse('2026-12-04T12:30:00Z') },
          { ...expiredSearchMatch, text: '当天较早的历史', timestampMs: Date.parse('2026-12-05T12:30:00Z') },
        ], topSequence: messages.at(-1).sequence };
      }
      if (slowHistoryPage && query.before) {
        if (query.before !== messages[0].sequence) throw new Error('incorrect older history cursor');
        await new Promise((resolve) => {
          window.slowHistoryFixture = {
            release: resolve,
            publish() {
              const next = (BigInt(messages.at(-1).sequence) + 1n).toString();
              messages.push({ ...messages[0], sequence: next, randomId: next, text: '分页期间的新消息' });
              reportDialogs?.();
            },
          };
        });
        return { messages: [{ ...searchMatch, text: '前插的旧消息' }, messages[0]], topSequence: messages.at(-1).sequence };
      }
      if (groupNotifications && conversation === 'chat:' + groupId) window.groupNotificationFixture.historyReads.push(query);
      if (liveAnnouncements && query.before) {
        return { messages: [searchMatch], topSequence: messages.at(-1).sequence };
      }
      if (groupNotifications && query.around) {
        if (conversation !== 'chat:' + groupId || query.around !== messages[7].sequence) throw new Error('unexpected group notification anchor');
        return { messages: messages.slice(5, 10), topSequence: messages.at(-1).sequence };
      }
      return {
        messages: query.around === expiredSearchMatch.sequence
          ? [searchMatchRetracted ? { ...expiredSearchMatch, text: '', retracted: true } : expiredSearchMatch]
          : query.around === searchMatch.sequence ? [searchMatch] : messages,
        topSequence: messages.at(-1).sequence,
      };
    },
    readAttachment: async ({ fileId }, signal) => {
      signal.throwIfAborted();
      if (rangePlayback) ++window.rangePlaybackFixture.wholeReads;
      if (groupFileDenied) throw Object.assign(new Error('RPC error: 404 - ATTACHMENT_NOT_AVAILABLE'), { apiCode: 404 });
      if (!attachments.has(fileId)) throw new Error('Attachment unavailable');
      if (delayAttachmentRead) {
        delayAttachmentRead = false;
        await new Promise((resolve) => {
          window.attachmentReadFixture = { finish: resolve, get cancelled() { return signal.aborted; } };
        });
      }
      return attachments.get(fileId);
    },
    ...(rangePlayback && { async readAttachmentRange({ fileId }, { start, end }, signal) {
      signal.throwIfAborted();
      const state = window.rangePlaybackFixture;
      state.ranges.push([Number(start), Number(end)]);
      if (state.failure?.start === Number(start) && state.failure.remaining > 0) {
        state.failure.remaining--;
        state.failure.onFailure?.();
        throw Object.assign(new Error('RPC error: 503 - ATTACHMENT_STORAGE_UNAVAILABLE'), { apiCode: 503 });
      }
      if (state.hold === Number(start)) {
        await new Promise((resolve, reject) => signal.addEventListener('abort', () => {
          state.aborted.push(Number(start));
          reject(signal.reason);
        }, { once: true }));
      }
      if (state.deny) throw Object.assign(new Error('RPC error: 404 - ATTACHMENT_NOT_AVAILABLE'), { apiCode: 404 });
      return attachments.get(fileId).slice(Number(start), Number(end) + 1);
    } }),
    createClientMessageId: () => crypto.randomUUID(),
    queueText: async (_conversation, id, text) => {
      const root = document.getElementById('root');
      root.dataset.queued = String(Number(root.dataset.queued ?? '0') + 1);
      if (delayTextSubmission) await new Promise((resolve) => { window.finishTextSubmission = resolve; });
      if (controllableReceipt) {
        const sequence = String(messages.length + 1);
        messages.push({ authorId: '41', randomId: sequence, sequence, text, outgoing: true, timestampMs: Date.now() });
        attachmentReceipts.set(id, { state: 'sent', convSeq: sequence, randomId: sequence, pts: sequence });
      }
    },
    getDeliveryState: async (id) => {
      if (controllableReceipt && !attachmentReceipts.has(id)
        && observedAttachmentSends.submissions.some((operation) => operation.id === id)) {
        observedAttachmentSends.receiptLookups++;
        if (attachmentReceiptFailure) throw new Error('fixture attachment receipt unavailable');
        await pendingAttachmentReceipt;
      }
      return textEdit ? editReceipts.get(id) ?? { state: 'queued' }
        : retraction ? retractionReceipts.get(id) ?? { state: 'queued' }
        : reactions ? reactionReceipts.get(id) ?? { state: 'queued' }
          : sendAttachments ? attachmentReceipts.get(id) ?? null : ({ state: 'rejected', code: 403 });
    },
    subscribeChanges: (listener) => { reportDialogs = listener; return () => { reportDialogs = undefined; }; },
    markRead: async (conversation, sequence) => {
      if (searchMessages) searchReadReceipts.push([conversation, sequence]);
      if (historyResume) window.historyResumeFixture.reads.push([conversation, sequence]);
      if (directoryRefresh) {
        const fixture = window.directoryRefreshFixture;
        fixture.reads.push([conversation, sequence]);
        if (!document.querySelector('.message-list [data-message-sequence="' + sequence + '"]')) {
          fixture.unrenderedReads.push(sequence);
        }
      }
    },
    ...(messageSearch && { searchMessages: messageSearch }),
    ...(queueForward && { queueForward }),
    ...(queueTextEdit && { queueTextEdit }),
    ...(queueRetraction && { queueRetraction }),
    ...(queueReaction && { queueReaction }),
    ...(roster && { verifyGroup: rosterPort.verifyGroup, getGroupRoster: rosterPort.getGroupRoster,
      changeGroupMembership: rosterPort.changeGroupMembership, subscribeGroupRoster: rosterPort.subscribeGroupRoster,
      subscribeChanges: rosterPort.subscribeChanges, createClientMessageId: () => '018f9bea-39c8-7c3a-b27a-e11388c4db' + rosterOperation++ }),
    ...(groupTyping && { setTyping: rosterPort.setTyping, subscribeTyping: rosterPort.subscribeTyping }),
    ...(groupInfo && { editGroupInfo: rosterPort.editGroupInfo }),
    ...(groupNotifications && { subscribeIncoming: rosterPort.subscribeIncoming }),
    ...(liveAnnouncements && { subscribeIncoming(listener) {
      incomingListeners.add(listener);
      return () => incomingListeners.delete(listener);
    } }),
    ...(groupReply && { queueTextReply: groupReplyPort.queueTextReply }),
    ...(createGroupFixture && { createGroup: creationPort.createGroup, verifyGroup: creationPort.verifyGroup,
      createClientMessageId: () => '018f9bea-39c8-7c3a-b27a-e11388c4db65' }),
    ...((retraction || reactions) && { verifyGroup: async (id) => {
      if (id !== groupId) throw new Error('group scope mismatch');
      return { groupId, title: reactions ? '回应验收群' : '撤回验收群' };
    } }),
    ...(setDialogUnread && { setDialogUnread }),
    ...(typing && { subscribeTyping: liveTyping.subscribeTyping, setTyping: liveTyping.setTyping }),
    ...((pinDialogs || pinGroup) && { async setDialogPinned(conversation, pinned) {
      if (pinGroup && conversation === 'chat:' + groupId) groupPinned = pinned;
      else if (pinDialogs && conversation === 'dm:41:43') carolPinned = pinned;
      else throw new Error('selected dialog mismatch');
    } }),
    ...(sendAttachments && { attachmentUploads: {
      async upload(conversation, id, file, signal, progress) {
        if (conversation !== 'dm:41:42') throw new Error('upload conversation mismatch');
        signal.throwIfAborted();
        if (interruptAttachment) {
          observedAttachmentSends.uploads.push({ conversation, id });
          if (observedAttachmentSends.uploads.length === 1) {
            progress(6);
            throw new Error('fixture upload interruption');
          }
          progress(2);
          signal.addEventListener('abort', () => { observedAttachmentSends.cancelled = true; }, { once: true });
          await new Promise((resolve) => { observedAttachmentSends.finishUpload = resolve; });
        }
        const bytes = new Uint8Array(await file.arrayBuffer());
        if (controllableReceipt || attachmentNotReady) observedAttachmentSends.uploads.push({ conversation, id });
        if (attachmentRejection) {
          observedAttachmentSends.uploads.push({ conversation, id, bytes: Array.from(bytes) });
          if (observedAttachmentSends.uploads.length === 2) throw new Error('fixture re-upload interruption');
        }
        progress(bytes.length);
        attachments.set(id, { bytes, name: file.name });
        if (signal.aborted) observedAttachmentSends.lateUploadCompleted = true;
        return { fileId: id, kind: 'file' };
      },
      async queue(conversation, id, object, caption) {
        if (conversation !== 'dm:41:42' || object.fileId !== id || !attachments.has(id)) throw new Error('invalid upload receipt');
        if (attachmentNotReady) {
          const tried = observedAttachmentSends.submissions.some((attempt) => attempt.id === id);
          observedAttachmentSends.submissions.push({ conversation, id, caption });
          if (!tried) throw { kind: 'NotReady' };
        }
        if (interruptAttachment || controllableReceipt) {
          observedAttachmentSends.submissions.push({ conversation, id, caption });
          observedAttachmentSends.confirm = () => {
            commitAttachment(id, caption);
            releaseAttachmentReceipt?.();
          };
          throw new Error('fixture reply lost after enqueue');
        }
        if (attachmentRejection) {
          observedAttachmentSends.submissions.push({ conversation, id, caption });
          if (observedAttachmentSends.submissions.length === 1) {
            attachmentReceipts.set(id, { state: 'rejected', code: attachmentRejection });
            return;
          }
        }
        commitAttachment(id, caption);
      },
    } }),
  };
  const root = createRoot(document.getElementById('root'));
  if (new URL(location.href).searchParams.has('attachment-authority')) {
    const renderCard = (read) => {
      const attachment = messages.find((message) => message.attachment)?.attachment;
      if (attachment) root.render(React.createElement(MessageAttachmentCard, { attachment, read }));
    };
    window.attachmentAuthorityFixture = {
      delay() { delayAttachmentRead = true; },
      withdraw() { renderCard(undefined); },
      restore() { renderCard(port.readAttachment); },
    };
    renderCard(port.readAttachment);
  } else root.render(React.createElement(PrivateChatWorkspace, {
    scope, port, browserPush, onLogout: async () => {}, syncLocation: notificationAddress || (rangePlayback && location.pathname === '/im'),
    ...(deviceManagement && {
      readCurrentDevice: async () => window.readCurrentDeviceFixture?.() ?? { expiresAt: '2099-01-01T00:00:00Z' },
      deviceManagement: {
        list: () => new HttpAuthDeviceSessionHost().listNativeDevices('mpdv_fixture', 'mp_dk_00000000000000000000000001'),
        logout: (device) => new HttpAuthDeviceSessionHost().logoutNativeDevice('mpdv_fixture', device),
      },
    }),
    ...(window.chatAccessibilityFixture && { subscribeConnectivity: (_scope, report) => {
      reportConnectivity = report;
      return () => { reportConnectivity = undefined; };
    } }),
  }));
`;

/** Runs the narrow production chat view with a fixture at its SDK boundary. */
async function withMobileChat(run, query = '', contextOptions = {}, pathname = '/__reply-fixture__') {
  const fixtureHtml = '<!doctype html><html lang="zh"><head><meta charset="UTF-8"></head><body><div id="root"></div><script type="module" src="/__reply-fixture__.js"></script></body></html>';
  const server = await createServer({
    configFile: fileURLToPath(new URL('../vite.config.ts', import.meta.url)),
    server: { host: '127.0.0.1', port: 0 },
    plugins: [{
      name: 'reply-jump-fixture',
      resolveId(id) { if (id === '/__reply-fixture__.js') return '\0reply-jump-fixture'; },
      load(id) { if (id === '\0reply-jump-fixture') return fixture; },
      configureServer(server) {
        server.middlewares.use('/__other-app-worker.js', (_request, response) => {
          response.setHeader('Content-Type', 'text/javascript');
          response.end(`
            self.addEventListener('install', event => event.waitUntil(self.skipWaiting()));
            self.addEventListener('activate', event => event.waitUntil(self.clients.claim()));
          `);
        });
        server.middlewares.use('/im/media/', (_request, response) => {
          response.statusCode = 404;
          response.end();
        });
        if (pathname !== '/__reply-fixture__') {
          server.middlewares.use(async (request, response, next) => {
            if (request.url?.split('?')[0] !== pathname) { next(); return; }
            try {
              const html = await server.transformIndexHtml(pathname, fixtureHtml);
              response.setHeader('Content-Type', 'text/html');
              response.end(html);
            } catch (error) { next(error); }
          });
        }
      },
    }],
  });
  let browser;
  try {
    await server.listen();
    const origin = `http://127.0.0.1:${server.httpServer.address().port}`;
    browser = await launchTestBrowser();
    const context = await browser.newContext({ viewport: { width: 390, height: 844 }, ...contextOptions });
    const page = await context.newPage();
    const url = `${origin}${pathname}${query}`;
    if (pathname === '/__reply-fixture__') {
      const html = await server.transformIndexHtml(pathname, fixtureHtml);
      await context.route(url, (route) => route.fulfill({ contentType: 'text/html', body: html }));
    }
    await page.goto(url);
    await run(page);
  } finally {
    await browser?.close();
    await server.close();
  }
}

test('should return focus to the composer as soon as the send button submits the draft', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: /Bob/ }).click();
    const draft = page.getByRole('textbox', { name: '消息', exact: true });
    const send = page.getByRole('button', { name: '发送', exact: true });
    await draft.fill('第一条消息');
    await send.focus();
    await page.keyboard.press('Enter');
    await page.waitForFunction(() => typeof window.finishTextSubmission === 'function');
    assert.equal(await send.isDisabled(), true);
    assert.equal(await draft.evaluate((field) => field === document.activeElement), true,
      'The composer must be ready to type while local persistence is pending');

    await page.keyboard.press('ControlOrMeta+A');
    await page.keyboard.insertText('下一段');
    const elsewhere = page.getByRole('button', { name: '返回会话列表' });
    await elsewhere.focus();
    await page.evaluate(() => window.finishTextSubmission());
    await page.waitForFunction(() => !document.querySelector('.send-button').disabled);
    assert.equal(await draft.inputValue(), '下一段');
    assert.equal(await elsewhere.evaluate((button) => button === document.activeElement), true);
    assert.equal(await page.locator('#root').getAttribute('data-queued'), '1');
  }, '?delay-text-submission');
});

test('should keep composer keyboard instructions available during sending without announcing them as status', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: /Bob/ }).click();
    const draft = page.getByRole('textbox', { name: '消息', exact: true });
    const instructions = 'Enter 发送 · Shift + Enter 换行';
    const chromium = page.context().browser().browserType().name() === 'chromium';
    const devtools = chromium ? await page.context().newCDPSession(page) : null;

    /** Verifies the focused input's description and its Chromium accessibility-tree projection. */
    async function expectDescription() {
      const projection = await draft.evaluate((input) => ({
        focused: document.activeElement === input,
        description: input.ariaDescribedByElements?.map((label) => label.textContent.trim()).join(' ') || null,
      }));
      assert.deepEqual(projection, { focused: true, description: instructions });
      if (devtools) assert.equal(await focusedAccessibilityDescription(devtools), instructions);
    }

    await draft.focus();
    await expectDescription();
    const liveStatus = page.locator('.message-composer').getByRole('status');
    assert.equal(await liveStatus.textContent(), '');
    const originalStatus = await liveStatus.elementHandle();
    await draft.fill('发送时保留输入说明');
    await page.keyboard.press('Shift+Enter');
    assert.equal(await draft.inputValue(), '发送时保留输入说明\n');
    await page.keyboard.press('Enter');
    await page.waitForFunction(() => typeof window.finishTextSubmission === 'function');
    await liveStatus.getByText('正在发送消息…', { exact: true }).waitFor();
    assert.match(await liveStatus.ariaSnapshot(), /正在发送消息…/);
    assert.equal(await liveStatus.evaluate((element, original) => element === original, originalStatus), true);
    await expectDescription();

    const back = page.getByRole('button', { name: '返回会话列表' });
    await back.click();
    await page.getByRole('button', { name: /Carol/ }).click();
    await page.getByRole('heading', { name: 'Carol', exact: true }).waitFor();
    assert.equal(await liveStatus.textContent(), '');
    await back.click();
    await page.getByRole('button', { name: /Bob/ }).click();
    await liveStatus.getByText('正在发送消息…', { exact: true }).waitFor();
    await draft.focus();
    await expectDescription();

    await page.evaluate(() => window.finishTextSubmission());
    await page.getByRole('article', { name: '发送失败的消息' }).waitFor();
    assert.equal(await liveStatus.textContent(), '');
    await expectDescription();
    assert.equal(await page.locator('#root').getAttribute('data-queued'), '1');
    await originalStatus.dispose();
    await devtools?.detach();
  }, '?delay-text-submission&chat-accessibility');
});

test('should keep chat controls and metadata at minimum text contrast', { timeout: 30000 }, async (t) => {
  await withMobileChat(async (page) => {
    await page.setViewportSize({ width: 1280, height: 840 });
    const list = page.getByRole('navigation', { name: '会话列表' });
    await list.getByRole('button', { name: /Carol.*2 条未读/ }).waitFor();
    await list.getByRole('button', { name: /Bob/ }).click();
    await page.locator('.message-bubble.is-outgoing time').waitFor();
    const surfaces = {
      'conversation section': '.chat-conversations .section-title',
      'selected conversation name': '.conversation-row.is-selected .conversation-name',
      'selected conversation preview': '.conversation-row.is-selected .conversation-preview',
      'unselected conversation preview': '.conversation-row:not(.is-selected) .conversation-preview',
      'unread count': '.conversation-row:not(.is-selected) .unread-badge',
      'username': '.public-username-label input',
      'chat subtitle': '.chat-heading p',
      'incoming message time': '.message-bubble:not(.is-outgoing) time',
      'outgoing message time': '.message-bubble.is-outgoing time',
      'composer instructions': '.composer-hint',
      'connection status': '.sidebar-footer [role="status"]',
      'search placeholder': '.conversation-search input',
      'composer placeholder': '.message-composer textarea',
    };
    /** Measures the text contrast from the current rendered colors. */
    const measure = (surfaces) => page.evaluate((surfaces) => {
      /** Parses computed sRGB channels, including alpha where present. */
      function rgb(value) { return value.match(/\d+(?:\.\d+)?/g).map(Number); }
      /** Computes WCAG relative luminance for an opaque sRGB color. */
      function luminance(value) {
        const channels = value.slice(0, 3).map((channel) => {
          const srgb = channel / 255;
          return srgb <= 0.04045 ? srgb / 12.92 : ((srgb + 0.055) / 1.055) ** 2.4;
        });
        return channels[0] * 0.2126 + channels[1] * 0.7152 + channels[2] * 0.0722;
      }
      /** Finds the closest opaque background for the measured chat surfaces. */
      function background(element) {
        for (let parent = element; parent; parent = parent.parentElement) {
          const channels = rgb(getComputedStyle(parent).backgroundColor);
          if (channels[3] === 0) continue;
          if ((channels[3] ?? 1) !== 1) throw new Error('Contrast fixture requires an opaque surface');
          return luminance(channels);
        }
        throw new Error('Contrast fixture is missing a background');
      }
      return Object.entries(surfaces).map(([label, selector]) => {
        const element = document.querySelector(selector);
        if (!element) throw new Error('Missing contrast surface: ' + label);
        const pseudo = label.endsWith('placeholder') ? '::placeholder' : null;
        const style = getComputedStyle(element, pseudo);
        const channels = rgb(style.color);
        if ((channels[3] ?? 1) !== 1 || Number(style.opacity) !== 1) throw new Error('Contrast fixture requires opaque text: ' + label);
        const foreground = luminance(channels);
        const base = background(element);
        return [label, (Math.max(foreground, base) + 0.05) / (Math.min(foreground, base) + 0.05)];
      });
    }, surfaces);
    const desktop = await measure(surfaces);
    const chatSurfaces = Object.fromEntries(Object.entries(surfaces).filter(([label]) =>
      ['chat subtitle', 'incoming message time', 'outgoing message time', 'composer instructions', 'composer placeholder'].includes(label)));
    const listSurfaces = Object.fromEntries(Object.entries(surfaces).filter(([label]) => !(label in chatSurfaces)));
    await page.setViewportSize({ width: 390, height: 844 });
    const back = page.getByRole('button', { name: '返回会话列表' });
    await back.waitFor();
    const mobileChat = await measure(chatSurfaces);
    await back.click();
    await list.waitFor();
    const mobileList = await measure(listSurfaces);
    t.diagnostic(JSON.stringify(Object.fromEntries(Object.entries({ desktop, mobileChat, mobileList }).map(
      ([view, values]) => [view, { samples: values.length, minimum: Math.min(...values.map(([, ratio]) => ratio)) }],
    ))));
    for (const values of [desktop, mobileChat, mobileList]) assert.deepEqual(values.filter(([, ratio]) => ratio < 4.5), []);
  }, '?chat-accessibility&text-edit');
});

test('should retain keyboard focus indicators on search and compose in desktop, narrow and forced colors', { timeout: 30000 }, async (t) => {
  await withMobileChat(async (page) => {
    /** Checks that the active field's outline remains visible beside the field border. */
    async function checkIndicator(field, mode) {
      await field.waitFor();
      const result = await field.evaluate((input) => {
        const container = input.closest('.conversation-search, .composer-field');
        const { outlineStyle, outlineWidth, outlineColor } = getComputedStyle(container);
        const surfaceColor = getComputedStyle(container).backgroundColor;
        return { active: document.activeElement === input, outlineStyle, outlineWidth, outlineColor, surfaceColor };
      });
      t.diagnostic(`${mode} ${await field.getAttribute('aria-label') ?? '消息'} ${JSON.stringify(result)}`);
      assert.equal(result.active, true, `${mode} must reach the field using the keyboard`);
      assert.equal(result.outlineStyle, 'solid', `${mode} focus must have an outline that survives forced colors`);
      assert.ok(parseFloat(result.outlineWidth) >= 2, `${mode} focus indicator must be at least 2 CSS pixels wide`);
      /** Measures opaque sRGB luminance from the computed browser style. */
      function luminance(color) {
        const channels = color.match(/\d+/g).slice(0, 3).map((channel) => {
          const srgb = Number(channel) / 255;
          return srgb <= 0.04045 ? srgb / 12.92 : ((srgb + 0.055) / 1.055) ** 2.4;
        });
        return channels[0] * 0.2126 + channels[1] * 0.7152 + channels[2] * 0.0722;
      }
      const colors = [luminance(result.outlineColor), luminance(result.surfaceColor)];
      const contrast = (Math.max(...colors) + 0.05) / (Math.min(...colors) + 0.05);
      assert.ok(contrast >= 3, `${mode} focus indicator contrast was ${contrast}`);
    }
    const viewports = [1280, 390];
    const chromium = page.context().browser().browserType().name() === 'chromium';
    const modes = chromium ? ['forced colors', 'default'] : ['default'];
    for (const mode of modes) {
      await page.emulateMedia({ forcedColors: mode === 'default' ? 'none' : 'active' });
      assert.equal(await page.evaluate(() => matchMedia('(forced-colors: active)').matches), mode === 'forced colors');
      for (const width of viewports) {
        await page.setViewportSize({ width, height: 844 });
        await page.reload();
        await page.getByRole('button', { name: '新建会话', exact: true }).focus();
        await page.keyboard.press('Tab');
        await checkIndicator(page.getByRole('searchbox', { name: '搜索会话' }), `${mode} at ${width}px`);
        await page.getByRole('button', { name: /Bob/ }).click();
        await page.getByRole('heading', { name: 'Bob', exact: true }).focus();
        await page.keyboard.press('Tab');
        await page.keyboard.press('Enter');
        await checkIndicator(page.getByRole('textbox', { name: '消息', exact: true }), `${mode} at ${width}px`);
      }
    }
  });
});

test('should move narrow chat focus to its heading and return to the same conversation row by keyboard', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    const list = page.getByRole('navigation', { name: '会话列表' });
    const row = list.getByRole('button', { name: /Bob/ });
    await row.focus();
    await page.keyboard.press('Enter');
    const chat = page.getByRole('main', { name: '消息会话' });
    const heading = chat.getByRole('heading', { name: 'Bob' });
    await heading.waitFor();
    assert.equal(await heading.evaluate((element) => element === document.activeElement), true,
      'Keyboard entry must focus the conversation heading instead of losing focus when the list is hidden');
    assert.equal(await list.isVisible(), false);
    const draft = chat.getByRole('textbox', { name: '消息', exact: true });
    await draft.fill('往返时保留草稿');
    await page.keyboard.press('Escape');
    await list.waitFor();
    await page.waitForFunction(() => document.activeElement?.matches('#conversation-list .conversation-row[aria-pressed="true"]'));
    assert.equal(await row.evaluate((element) => element === document.activeElement), true);
    await page.keyboard.press('Enter');
    await heading.waitFor();
    assert.equal(await heading.evaluate((element) => element === document.activeElement), true);
    assert.equal(await draft.inputValue(), '往返时保留草稿');
  });
});

test('should skip from the conversation title to the active composer without traversing the timeline', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    const skip = page.getByRole('link', { name: '跳转到消息输入框', exact: true });
    assert.equal(await skip.count(), 0);
    await page.getByRole('button', { name: /Bob/ }).click();
    const timeline = page.getByRole('log', { name: '聊天记录' });
    const heading = page.getByRole('heading', { name: 'Bob', exact: true });
    const draft = page.getByRole('textbox', { name: '消息', exact: true });
    await draft.fill('保留这段普通草稿');
    await timeline.evaluate((log) => { log.scrollTop = 0; });
    for (const width of [390, 1280]) {
      await page.setViewportSize({ width, height: 844 });
      await heading.focus();
      const before = await timeline.evaluate((log) => log.scrollTop);
      const address = page.url();
      await page.keyboard.press('Tab');
      assert.equal(await skip.evaluate((link) => link === document.activeElement, null, { timeout: 3000 }), true);
      await page.keyboard.press('Enter');
      assert.equal(await draft.evaluate((input) => input === document.activeElement), true);
      assert.equal(await timeline.evaluate((log) => log.scrollTop), before);
      assert.equal(await draft.inputValue(), '保留这段普通草稿');
      assert.equal(page.url(), address);
    }

    await page.getByRole('button', { name: '编辑这条消息', exact: true }).press('Enter');
    const editor = page.getByRole('textbox', { name: '编辑消息正文' });
    await editor.fill('未保存的编辑内容');
    await heading.focus();
    await page.keyboard.press('Tab');
    const skipEditor = page.getByRole('link', { name: '跳转到编辑输入框' });
    assert.equal(await skipEditor.evaluate((link) => link === document.activeElement), true);
    await page.keyboard.press('Enter');
    assert.equal(await editor.evaluate((input) => input === document.activeElement), true);
    assert.equal(await editor.inputValue(), '未保存的编辑内容');
    await page.keyboard.press('Escape');
    await draft.waitFor();
    assert.equal(await draft.inputValue(), '保留这段普通草稿');
  }, '?text-edit');
});

test('should keep the latest reading position when a slow history page and a live message arrive', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: /Bob/ }).click();
    const timeline = page.getByRole('log', { name: '聊天记录' });
    await timeline.getByText('消息 45', { exact: true }).waitFor({ state: 'attached' });
    const draft = page.getByRole('textbox', { name: '消息', exact: true });
    await draft.fill('继续阅读时保留的草稿');
    await timeline.evaluate((log) => { log.scrollTop = 0; });
    await timeline.getByRole('button', { name: '加载更早消息' }).click();
    await page.waitForFunction(() => typeof window.slowHistoryFixture?.release === 'function', null, { timeout: 5000 });
    await timeline.evaluate((log) => { log.scrollTop = 635; });

    const position = () => timeline.evaluate((log) => {
      const top = log.getBoundingClientRect().top;
      const row = [...log.querySelectorAll('[data-message-sequence]')].find((message) => message.getBoundingClientRect().bottom > top);
      return { sequence: row.dataset.messageSequence, offset: row.getBoundingClientRect().top - top };
    });
    const anchor = await position();
    assert.ok(BigInt(anchor.sequence) > 9007199254741100n);
    await page.evaluate(() => window.slowHistoryFixture.publish());
    await timeline.getByText('分页期间的新消息', { exact: true }).waitFor({ state: 'attached' });
    await page.evaluate(() => window.slowHistoryFixture.release());
    await timeline.getByText('前插的旧消息', { exact: true }).waitFor({ state: 'attached' });
    const after = await position();
    assert.equal(after.sequence, anchor.sequence, 'Keep the first message visible when the reader scrolled during the request');
    assert.ok(Math.abs(after.offset - anchor.offset) <= 2, `Prepend moved the reading position by ${after.offset - anchor.offset}px`);
    assert.equal(await timeline.getByText('消息 1', { exact: true }).count(), 1);
    assert.equal(await timeline.getByRole('article').count(), 47);
    assert.equal(await draft.inputValue(), '继续阅读时保留的草稿');
  }, '?slow-history-page');
});

test('should return to an older reading position in the retained mobile conversation after a message arrives on the list', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.bringToFront();
    const conversations = page.getByRole('navigation', { name: '会话列表' });
    const bob = conversations.getByRole('button', { name: /Bob/ });
    await bob.click();
    await page.waitForURL(/\/im\/c\/conv_[0-9a-f]{64}$/);
    const timeline = page.locator('.message-list');
    await timeline.getByText('消息 45', { exact: true }).waitFor({ state: 'attached' });
    await page.waitForFunction(() => window.historyResumeFixture.reads.some(([, sequence]) => sequence === '9007199254741144'));
    const draft = page.getByRole('textbox', { name: '消息', exact: true });
    await draft.fill('在旧消息中保留的草稿');
    await timeline.getByRole('button', { name: '加载更早消息' }).click();
    const older = timeline.getByText('较早的消息 18', { exact: true });
    await older.waitFor();
    await older.evaluate((text) => {
      const log = text.closest('.message-list');
      log.scrollTop += text.closest('article').getBoundingClientRect().top - log.getBoundingClientRect().top + 7;
    });
    const position = () => timeline.evaluate((log) => {
      const top = log.getBoundingClientRect().top;
      const row = [...log.querySelectorAll('[data-message-sequence]')].find((message) => message.getBoundingClientRect().bottom > top);
      return { sequence: row.dataset.messageSequence, offset: row.getBoundingClientRect().top - top };
    });
    const before = await position();
    assert.equal(before.sequence, '9007199254741093');
    await page.goBack();
    await conversations.waitFor();
    const incoming = await page.evaluate(() => window.historyResumeFixture.publish());
    await timeline.getByText('列表期间收到的消息', { exact: true }).waitFor({ state: 'attached' });
    assert.equal(await page.evaluate((sequence) => window.historyResumeFixture.reads.some(([, read]) => read === sequence), incoming), false);

    await page.evaluate(() => window.historyResumeFixture.hold());
    await bob.press('Enter');
    await page.waitForFunction(() => typeof window.historyResumeFixture.finish === 'function');
    const visibleBeforeValidation = await timeline.isVisible();
    await page.evaluate(() => window.historyResumeFixture.finish());
    await timeline.waitFor({ state: 'visible' });
    const after = await position();
    assert.deepEqual({ visibleBeforeValidation, firstSequence: after.sequence },
      { visibleBeforeValidation: false, firstSequence: before.sequence });
    assert.ok(Math.abs(after.offset - before.offset) <= 2, JSON.stringify({ before, after }));
    assert.equal(await draft.inputValue(), '在旧消息中保留的草稿');
    assert.equal(await page.evaluate((sequence) => window.historyResumeFixture.reads.some(([, read]) => read === sequence), incoming), false);
    await page.getByRole('button', { name: '返回最新' }).press('Enter');
    await page.waitForFunction((sequence) => window.historyResumeFixture.reads.some(([, read]) => read === sequence), incoming);
  }, '?history-resume&notification-address');
});

test('should not reopen a retained conversation after the user selects a different conversation during verification', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    const conversations = page.getByRole('navigation', { name: '会话列表' });
    const bob = conversations.getByRole('button', { name: /Bob/ });
    await bob.click();
    const timeline = page.getByRole('log', { name: '聊天记录' });
    await timeline.getByRole('button', { name: '加载更早消息' }).click();
    await timeline.getByText('较早的消息 1', { exact: true }).waitFor();
    await page.getByRole('button', { name: '返回会话列表' }).click();
    await page.evaluate(() => window.historyResumeFixture.hold());
    await bob.press('Enter');
    await page.waitForFunction(() => typeof window.historyResumeFixture.finish === 'function');
    await conversations.getByRole('button', { name: /Carol/ }).click();
    const carol = page.getByRole('heading', { name: 'Carol', exact: true });
    await carol.waitFor();
    const draft = page.getByRole('textbox', { name: '消息', exact: true });
    await draft.fill('Carol 的独立草稿');
    await page.getByRole('button', { name: '返回会话列表' }).click();
    await page.evaluate(() => {
      window.historyResumeFixture.finish();
      return new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    });
    assert.equal(await conversations.isVisible(), true);
    assert.equal(await timeline.count(), 0);
    await conversations.getByRole('button', { name: /Carol/ }).press('Enter');
    await carol.waitFor();
    assert.equal(await draft.inputValue(), 'Carol 的独立草稿');
    assert.equal(await timeline.getByText('较早的消息 1', { exact: true }).count(), 0);
  }, '?history-resume&chat-accessibility');
});

test('should leave the mobile list visible when an older retained group history loses its authorization', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await openGroup(page, '成员验收群');
    const timeline = page.getByRole('log', { name: '聊天记录' });
    await timeline.getByRole('button', { name: '加载更早消息' }).click();
    await timeline.getByText('较早的消息 1', { exact: true }).waitFor();
    await page.getByRole('button', { name: '返回会话列表' }).click();
    const conversations = page.getByRole('navigation', { name: '会话列表' });
    const group = conversations.getByRole('button', { name: /成员验收群/ });
    await page.evaluate(() => window.historyResumeFixture.hold());
    await group.press('Enter');
    await page.waitForFunction(() => typeof window.historyResumeFixture.deny === 'function');
    assert.equal(await timeline.count(), 0);
    await page.evaluate(() => window.historyResumeFixture.deny());
    await page.getByRole('alert').getByText('当前账号无法打开此会话。', { exact: true }).waitFor();
    assert.equal(await group.count(), 0);
    assert.equal(await timeline.count(), 0);
    assert.equal(await page.getByText('较早的消息 1', { exact: true }).count(), 0);
    await page.waitForFunction(() => document.activeElement?.id === 'conversation-list');
  }, '?history-resume&group-roster');
});

test('should divide history by local dates without duplicating the day when older messages are loaded', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: /Bob/ }).click();
    const timeline = page.getByRole('log', { name: '聊天记录' });
    await timeline.getByText('消息 45', { exact: true }).waitFor({ state: 'attached' });
    const days = timeline.getByRole('heading', { level: 3 });
    const calendar = () => days.evaluateAll((headings) => headings.map((heading) => ({
      date: heading.querySelector('time').dateTime,
      label: heading.textContent,
      firstRow: heading.nextElementSibling.dataset.messageSequence,
    })));
    const fifth = { date: '2026-12-05', label: '2026年12月5日', firstRow: '9007199254741100' };
    const sixth = { date: '2026-12-06', label: '2026年12月6日', firstRow: '9007199254741122' };
    assert.deepEqual(await calendar(), [fifth, sixth]);
    const retracted = timeline.locator(`article[data-message-sequence="${sixth.firstRow}"]`);
    assert.equal(await retracted.locator('p').textContent(), '消息已撤回');
    assert.equal(await retracted.locator('time').getAttribute('datetime'), '2026-12-05T16:00:00.000Z');

    await timeline.evaluate((log) => { log.scrollTop = 0; });
    const anchor = timeline.locator(`article[data-message-sequence="${fifth.firstRow}"]`);
    const offset = () => anchor.evaluate((row) => row.getBoundingClientRect().top - row.closest('.message-list').getBoundingClientRect().top);
    const before = await offset();
    await timeline.getByRole('button', { name: '加载更早消息' }).click();
    await timeline.getByText('前一天的历史', { exact: true }).waitFor({ state: 'attached' });
    assert.deepEqual(await calendar(), [
      { date: '2026-12-04', label: '2026年12月4日', firstRow: '9007199254740993' },
      { ...fifth, firstRow: '9007199254740994' },
      sixth,
    ]);
    const after = await offset();
    assert.ok(Math.abs(after - before) <= 2, `The history anchor moved from ${before} to ${after} CSS pixels`);
    assert.equal(await timeline.getByRole('article').count(), 47);
    assert.equal(await timeline.evaluate((log) => log.scrollWidth <= log.clientWidth), true);
  }, '?history-dates', { timezoneId: 'Asia/Shanghai' });
});

test('should keep group tools and the conversation title in view when the chat reflows to 320 CSS pixels', { timeout: 30000 }, async (t) => {
  await withMobileChat(async (page) => {
    await page.setViewportSize({ width: 320, height: 440 });
    await openGroup(page, '成员验收群');
    const chat = page.getByRole('main', { name: '消息会话' });
    const heading = chat.getByRole('heading', { name: '成员验收群', exact: true });
    await heading.waitFor();
    const draft = chat.getByRole('textbox', { name: '消息', exact: true });
    const timeline = chat.getByRole('log', { name: '聊天记录' });
    const latest = chat.getByRole('button', { name: '返回最新', exact: true });
    await draft.fill('调整窗口时保留的群聊草稿');
    await timeline.evaluate((element) => { element.scrollTop = 0; element.dispatchEvent(new Event('scroll')); });
    await latest.waitFor();

    const widths = [];
    for (const width of [320, 390, 1280]) {
      await page.setViewportSize({ width, height: 440 });
      await page.waitForFunction(({ viewportWidth, narrow }) => innerWidth === viewportWidth &&
        Boolean(document.querySelector('.chat-header .back-button')) === narrow, { viewportWidth: width, narrow: width < 926 });
      const layout = await chat.evaluate((view) => {
        const header = view.querySelector('.chat-header').getBoundingClientRect();
        const heading = view.querySelector('.chat-heading h2');
        const title = heading.getBoundingClientRect();
        const composer = view.querySelector('.message-composer').getBoundingClientRect();
        const timeline = view.querySelector('.message-list').getBoundingClientRect();
        const actions = [...view.querySelectorAll('.chat-actions button')].map((button) => button.getBoundingClientRect());
        return { tools: actions.length, clippedTools: actions.filter((box) => box.left < header.left || box.right > header.right).length,
          titleWidth: heading.clientWidth, naturalTitleWidth: heading.scrollWidth, titleInView: title.left >= header.left && title.right <= header.right,
          wrappedTools: actions.some((box) => box.top >= title.bottom + 4), timelineHeight: timeline.height, composerVisible: composer.bottom <= innerHeight };
      });
      assert.equal(layout.tools, 5);
      assert.equal(layout.clippedTools, 0, `All five group actions must stay within the header at ${width} CSS pixels`);
      assert.equal(layout.titleInView, true);
      assert.equal(layout.titleWidth, layout.naturalTitleWidth, `The selected group title must remain readable at ${width} CSS pixels`);
      assert.ok(layout.timelineHeight > 100 && layout.composerVisible);
      if (width === 1280) assert.equal(layout.wrappedTools, false, 'The desktop tools remain in the header row');
      widths.push({ width, ...layout });
    }

    await page.setViewportSize({ width: 320, height: 440 });
    await latest.focus();
    await page.keyboard.press('Enter');
    await latest.waitFor({ state: 'detached' });
    assert.equal(await timeline.evaluate((element) => element === document.activeElement &&
      element.scrollTop + element.clientHeight >= element.scrollHeight - 8), true);
    assert.equal(await draft.inputValue(), '调整窗口时保留的群聊草稿');
    t.diagnostic(JSON.stringify({ browserEngine: process.env.MP_BROWSER_ENGINE ?? 'chromium', layout: widths, returnToLatestByKeyboard: true, draftRetained: true }));
  }, '?group-roster&message-search&pin-dialog&manual-unread');
});

test('should name each group sender by the verified identity even when two members share a nickname', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await openGroup(page, '成员验收群');
    const timeline = page.getByRole('log', { name: '聊天记录' });
    const expected = [
      ['消息 43', '同名成员 @c000000000000012'],
      ['消息 44', '群成员'],
      ['消息 45', '同名成员 @bob0000000000042'],
    ];
    for (const [text, name] of expected) {
      const row = timeline.getByRole('article', { name: '收到的消息', exact: true }).filter({ has: page.getByText(text, { exact: true }) });
      await row.waitFor();
      const label = row.locator('.message-author');
      await label.waitFor({ timeout: 3000 });
      await page.waitForFunction(({ id, name }) => document.getElementById(id)?.textContent === name,
        { id: await label.getAttribute('id'), name }, { timeout: 3000 });
      assert.equal(await row.getAttribute('aria-describedby'), await label.getAttribute('id'));
    }
    const lookups = await page.evaluate(() => window.groupAuthorsFixture.authorLookups);
    assert.deepEqual(lookups.filter((id) => id !== '41').sort(), ['42', '9007199254741994', '9007199254741995'].sort());
    assert.equal(await timeline.getByText('消息 44', { exact: true }).count(), 1);
  }, '?group-roster&group-authors');
});

test('should show group history before profiles resolve and discard a delayed name after leaving the group', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await openGroup(page, '成员验收群');
    await page.waitForFunction(() => typeof window.groupAuthorsFixture.release === 'function');
    const timeline = page.getByRole('log', { name: '聊天记录' });
    const row = timeline.getByRole('article', { name: '收到的消息', exact: true }).filter({ has: page.getByText('消息 43', { exact: true }) });
    await row.getByText('群成员', { exact: true }).waitFor();
    await page.getByRole('button', { name: '返回会话列表', exact: true }).click();
    await openGroup(page, '成员验收群');
    await row.getByText('再次进入时的昵称', { exact: true }).waitFor();
    await page.evaluate(async () => {
      window.groupAuthorsFixture.release();
      await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    });
    assert.equal(await row.locator('.message-author').textContent(), '再次进入时的昵称');
    assert.equal(await timeline.getByText('上次进入时的昵称', { exact: true }).count(), 0);
  }, '?group-roster&group-authors&hold-group-author');
});

test('should recover a temporarily unavailable group author when new history arrives from the same sender', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await openGroup(page, '成员验收群');
    const timeline = page.getByRole('log', { name: '聊天记录' });
    const old = timeline.getByRole('article').filter({ has: page.getByText('消息 43', { exact: true }) });
    const name = (row) => row.locator('.message-author');
    await page.waitForFunction(() => window.groupAuthorsFixture.authorLookups.includes('9007199254741994'));
    assert.equal(await name(old).textContent(), '群成员');
    const composer = page.getByRole('textbox', { name: '消息', exact: true });
    await composer.fill('获取资料期间保留的草稿');
    await page.evaluate(() => window.groupAuthorsFixture.publish());
    const incoming = timeline.getByRole('article').filter({ has: page.getByText('同一作者的后续消息', { exact: true }) });
    await incoming.waitFor();
    await name(incoming).getByText('@c000000000000012', { exact: true }).waitFor({ timeout: 3500 });
    assert.equal(await name(old).textContent(), '同名成员 @c000000000000012');
    assert.equal(await composer.inputValue(), '获取资料期间保留的草稿');
    const lookups = await page.evaluate(() => window.groupAuthorsFixture.authorLookups);
    assert.deepEqual(lookups.filter((id) => id !== '41').sort(), ['42', '9007199254741994', '9007199254741994', '9007199254741995'].sort());
  }, '?group-roster&group-authors&recover-group-author');
});

test('should announce reconnect and connection recovery in a narrow chat without leaving the draft', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: /Bob/ }).click();
    const draft = page.getByRole('textbox', { name: '消息', exact: true });
    await draft.fill('连接变化时保留输入');
    assert.equal(await page.getByRole('complementary', { name: '消息导航' }).isVisible(), false);
    const status = page.getByRole('status', { name: '连接状态', exact: true });
    await page.evaluate(() => window.chatAccessibilityFixture.connect(false));
    assert.equal(await status.count(), 1, 'Narrow mode must expose connection changes outside the hidden sidebar');
    await status.getByText('消息连接正在重连。', { exact: true }).waitFor();
    await page.evaluate(() => window.chatAccessibilityFixture.connect(true));
    await status.getByText('消息连接已建立。', { exact: true }).waitFor();
    assert.equal(await draft.evaluate((element) => element === document.activeElement), true);
    assert.equal(await draft.inputValue(), '连接变化时保留输入');
  }, '?chat-accessibility');
});

test('should announce increased unread counts while the conversation list is hidden without announcing initial or reduced counts', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: /Carol.*2 条未读/ }).waitFor();
    await page.getByRole('button', { name: /Bob/ }).click();
    const draft = page.getByRole('textbox', { name: '消息', exact: true });
    await draft.fill('未读通知不改变当前草稿');
    const status = page.getByRole('status', { name: '未读消息', exact: true });
    assert.equal(await status.count(), 1, 'Unread updates must have a persistent live region outside the hidden list');
    assert.equal((await status.textContent()).trim(), '');
    await page.evaluate(() => window.chatAccessibilityFixture.unread(3));
    await status.getByText('Carol 有 3 条未读消息。', { exact: true }).waitFor();
    assert.equal(await draft.evaluate((element) => element === document.activeElement), true);
    await page.evaluate(() => window.chatAccessibilityFixture.unread(0));
    await status.getByText('Carol 有 3 条未读消息。', { exact: true }).waitFor({ state: 'hidden' });
    assert.equal((await status.textContent()).trim(), '');
    await page.evaluate(() => window.chatAccessibilityFixture.unread(3));
    await status.getByText('Carol 有 3 条未读消息。', { exact: true }).waitFor();
    assert.equal(await draft.inputValue(), '未读通知不改变当前草稿');
  }, '?chat-accessibility');
});

test('should announce distinct current arrivals without reading initial or older history', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    page.setDefaultTimeout(5000);
    await page.getByRole('button', { name: /Bob/ }).click();
    const log = page.getByRole('log', { name: '聊天记录' });
    await log.getByText('消息 45', { exact: true }).waitFor();
    assert.equal(await log.getAttribute('aria-live'), 'off', 'Fetching a page must not announce all of its messages');
    const status = page.getByRole('status', { name: '当前会话新消息', exact: true });
    assert.equal(await status.textContent(), '');

    await log.getByRole('button', { name: '加载更早消息' }).click();
    await log.getByText('较早的关键词', { exact: true }).waitFor();
    await page.evaluate(() => window.liveAnnouncementFixture.publish(
      { sequence: '9007199254740993' },
      { sequence: '9007199254741201', id: '43', authorId: '43' },
      { sequence: '9007199254741202', appId: '902' },
      { sequence: '9007199254741203', authorId: '41' },
    ));
    const draft = page.getByRole('textbox', { name: '消息', exact: true });
    await draft.fill('继续编辑原来的草稿');
    await page.evaluate(() => window.liveAnnouncementFixture.publish(
      { sequence: '9007199254741146' },
      { sequence: '9007199254741145' },
      { sequence: '9007199254741146' },
    ));
    assert.ok(await page.evaluate(() => window.liveAnnouncementFixture.subscribers));
    await page.evaluate(() => new Promise((resolve) => setTimeout(resolve, 200)));
    assert.equal(await status.textContent(), '收到 2 条新消息。');
    assert.equal(await draft.evaluate((element) => document.activeElement === element), true);
    assert.equal(await draft.inputValue(), '继续编辑原来的草稿');
    await page.evaluate(() => window.liveAnnouncementFixture.unread(2));
    await page.locator('.conversation-row[aria-pressed="true"] [aria-label="2 条未读"]').waitFor({ state: 'attached' });
    assert.equal(await page.getByRole('status', { name: '未读消息', exact: true }).textContent(), '');

    await page.evaluate(() => window.liveAnnouncementFixture.publish({ sequence: '9007199254741150' }));
    await page.keyboard.press('Escape');
    await page.getByRole('button', { name: /Bob/ }).waitFor();
    await page.evaluate(() => new Promise((resolve) => setTimeout(resolve, 200)));
    assert.equal(await status.textContent(), '', 'Leaving a conversation clears its pending announcement');
  }, '?chat-accessibility&live-announcements');
});

test('should continue an empty search page and focus the older match in the mobile chat', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: /Bob/ }).click();
    const draft = page.getByLabel('消息', { exact: true });
    await draft.fill('保留草稿');
    await page.getByRole('button', { name: '搜索消息' }).click();
    const dialog = page.getByRole('dialog', { name: '搜索消息' });
    await dialog.getByRole('searchbox', { name: '搜索此会话' }).fill('关键词');
    await dialog.getByRole('button', { name: '搜索', exact: true }).click();
    await dialog.getByText('这段记录没有匹配消息。').waitFor();
    await dialog.getByRole('button', { name: '继续查找' }).click();
    const result = dialog.getByRole('button', { name: /较早的关键词/ });
    await result.focus();
    await page.keyboard.press('Enter');
    await dialog.waitFor({ state: 'hidden' });
    await page.waitForFunction(() => document.activeElement?.getAttribute('data-message-sequence') === '9007199254740993');
    assert.equal(await draft.inputValue(), '保留草稿');
    await page.getByRole('button', { name: '返回最新' }).click();
    await page.getByRole('log', { name: '聊天记录' }).getByText('消息 45', { exact: true }).waitFor();
  }, '?message-search');
});

test('should keep keyboard focus through search pagination, retry and the final match', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: /Bob/ }).click();
    const draft = page.getByLabel('消息', { exact: true });
    await draft.fill('分页期间的草稿');
    await page.getByRole('button', { name: '搜索消息' }).click();
    const dialog = page.getByRole('dialog', { name: '搜索消息' });
    const input = dialog.getByRole('searchbox', { name: '搜索此会话' });
    const reads = await page.evaluate(() => window.searchFixture.reads);
    await input.fill('关键词');
    await input.press('Enter');
    const more = dialog.getByRole('button', { name: '继续查找' });
    await more.focus();
    await page.keyboard.press('Enter');
    await page.waitForFunction(() => Boolean(window.searchFixture.rejectPage));
    assert.equal(await more.evaluate((button) => document.activeElement === button), true,
      'the continuation button must keep focus while the request is pending');
    await page.keyboard.press('Enter');
    assert.equal(await page.evaluate(() => window.searchFixture.requests.length), 2);
    await page.evaluate(() => window.searchFixture.rejectPage());
    await dialog.getByRole('alert').getByText('消息搜索失败，请重试。').waitFor();
    assert.equal(await more.evaluate((button) => document.activeElement === button), true);
    await page.keyboard.press('Enter');
    await page.waitForFunction(() => window.searchFixture.requests.length === 3);
    await dialog.getByText('这段记录没有匹配消息。').waitFor();
    assert.equal(await more.evaluate((button) => document.activeElement === button), true);
    await page.keyboard.press('Enter');
    const result = dialog.getByRole('button', { name: /较早的关键词/ });
    await result.waitFor();
    assert.equal(await result.evaluate((button) => document.activeElement === button), true);
    await page.keyboard.press('Enter');
    await dialog.waitFor({ state: 'hidden' });
    await page.waitForFunction(() => document.activeElement?.getAttribute('data-message-sequence') === '9007199254740993');
    assert.equal(await draft.inputValue(), '分页期间的草稿');
    assert.deepEqual(await page.evaluate(() => window.searchFixture.reads), reads);
    assert.deepEqual(await page.evaluate(() => window.searchFixture.requests.map((request) => request.before)),
      [undefined, '9007199254741060', '9007199254741060', '9007199254741025']);
  }, '?message-search&delayed-search-page');
});

test('should keep IME Escape inside contact, group member and message search dialogs', { timeout: 30000 }, async () => {
  const preserved = '保留输入的关键词';
  /** Exercises the post-composition key and the dialog's ordinary Escape behavior. */
  const checkDialog = async (page, name, field) => {
    const dialog = page.getByRole('dialog', { name, exact: true });
    const input = dialog.getByRole('searchbox', { name: field, exact: true });
    await input.focus();
    await input.dispatchEvent('compositionstart');
    await input.fill(preserved);
    await input.dispatchEvent('compositionend');
    const cancelAllowed = await input.evaluate((element) => {
      const candidate = new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true });
      Object.defineProperty(candidate, 'keyCode', { value: 229 });
      const allowed = element.dispatchEvent(candidate);
      if (allowed) element.closest('dialog').dispatchEvent(new Event('cancel', { cancelable: true }));
      return allowed;
    });
    assert.equal(cancelAllowed, false, name);
    assert.equal(await dialog.isVisible(), true);
    assert.equal(await input.inputValue(), preserved);
    assert.equal(await input.evaluate((element) => document.activeElement === element), true);
    const dismiss = dialog.getByRole('button', { name: /^(关闭|取消)$/ });
    // Use a dialog control so the native search input may keep its own Escape behavior.
    await dismiss.press('Escape');
    await dialog.waitFor({ state: 'hidden' });
  };
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: '新建会话', exact: true }).click();
    await checkDialog(page, '新建会话', '搜索用户');
    await page.getByRole('button', { name: '新建群聊', exact: true }).click();
    await checkDialog(page, '新建群聊', '搜索群成员');
  }, '?create-group');
  await withMobileChat(async (page) => {
    await openGroup(page, '成员验收群');
    const draft = page.getByRole('textbox', { name: '消息', exact: true });
    await draft.fill('搜索期间保留的消息草稿');
    await page.getByRole('button', { name: '群成员', exact: true }).click();
    await page.getByRole('dialog', { name: '群成员', exact: true }).getByRole('button', { name: '邀请成员', exact: true }).click();
    await checkDialog(page, '群成员', '搜索要邀请的用户');
    await page.getByRole('button', { name: '搜索消息', exact: true }).click();
    await checkDialog(page, '搜索消息', '搜索此会话');
    assert.equal(await draft.inputValue(), '搜索期间保留的消息草稿');
  }, '?group-roster&message-search');
});

test('should keep message search inside Chinese composition and navigate results with arrow keys', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: /Bob/ }).click();
    await page.getByRole('log', { name: '聊天记录' }).getByText('消息 45', { exact: true }).waitFor();
    const draft = page.getByLabel('消息', { exact: true });
    await draft.fill('搜索前的草稿');
    await page.getByRole('button', { name: '搜索消息' }).click();
    const dialog = page.getByRole('dialog', { name: '搜索消息' });
    const input = dialog.getByRole('searchbox', { name: '搜索此会话' });
    const reads = await page.evaluate(() => window.searchFixture.reads);

    await input.dispatchEvent('compositionstart');
    await input.fill('关键');
    await input.evaluate((field) => field.form.requestSubmit());
    await input.dispatchEvent('compositionend');
    await input.fill('关键词');
    const candidateAllowed = await input.evaluate((field) => {
      const candidate = new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true });
      Object.defineProperty(candidate, 'keyCode', { value: 229 });
      const allowed = field.dispatchEvent(candidate);
      if (allowed) field.form.requestSubmit();
      return allowed;
    });
    assert.equal(candidateAllowed, false);
    assert.deepEqual(await page.evaluate(() => window.searchFixture.requests), []);

    await input.press('Enter');
    await dialog.getByText('这段记录没有匹配消息。').waitFor();
    await dialog.getByRole('button', { name: '继续查找' }).click();
    const result = dialog.getByRole('button', { name: /较早的关键词/ });
    await result.waitFor();
    await input.press('ArrowDown');
    assert.equal(await result.evaluate((element) => document.activeElement === element), true);
    await page.keyboard.press('ArrowUp');
    assert.equal(await input.evaluate((element) => document.activeElement === element), true);
    await page.keyboard.press('ArrowDown');
    await page.keyboard.press('Enter');
    await dialog.waitFor({ state: 'hidden' });
    await page.waitForFunction(() => document.activeElement?.getAttribute('data-message-sequence') === '9007199254740993');
    assert.equal(await draft.inputValue(), '搜索前的草稿');
    assert.deepEqual(await page.evaluate(() => window.searchFixture.reads), reads);
    assert.deepEqual(await page.evaluate(() => window.searchFixture.requests), [
      { conversation: 'dm:41:42', keyword: '关键词', before: undefined },
      { conversation: 'dm:41:42', keyword: '关键词', before: '9007199254741060' },
    ]);
  }, '?message-search');
});

test('should drop a retracted search hit and focus an available older message without advancing the read position', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: /Bob/ }).click();
    const draft = page.getByLabel('消息', { exact: true });
    await draft.fill('搜索中的草稿');
    await page.getByRole('button', { name: '搜索消息' }).click();
    const reads = await page.evaluate(() => window.searchFixture.reads);
    const dialog = page.getByRole('dialog', { name: '搜索消息' });
    const searchbox = dialog.getByRole('searchbox', { name: '搜索此会话' });
    await searchbox.fill('关键词');
    await dialog.getByRole('button', { name: '搜索', exact: true }).click();
    await dialog.getByRole('button', { name: '继续查找' }).click();
    const expired = dialog.getByRole('button', { name: /随后撤回的关键词/ });
    await expired.focus();
    await page.evaluate(() => window.searchFixture.retract());
    await page.keyboard.press('Enter');
    await dialog.getByRole('alert').getByText('这条消息已不可用。').waitFor();
    assert.equal(await expired.count(), 0);
    assert.equal(await searchbox.evaluate((input) => document.activeElement === input), true);
    await dialog.getByRole('button', { name: /较早的关键词/ }).click();
    await dialog.waitFor({ state: 'hidden' });
    await page.waitForFunction(() => document.activeElement?.getAttribute('data-message-sequence') === '9007199254740993');
    assert.equal(await draft.inputValue(), '搜索中的草稿');
    assert.deepEqual(await page.evaluate(() => window.searchFixture.reads), reads);
  }, '?message-search&stale-search-result');
});

test('should show live typing in narrow chat and cancel local typing when returning to the list', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: /Bob/ }).click();
    const header = page.getByRole('main', { name: '消息会话' }).locator('.chat-heading');
    const status = header.getByText('正在输入…', { exact: true });
    const event = { kind: 'user_typing', peer_type: 1, actor_user_id: '42', peer_id_string: '42', is_typing: true };
    await page.evaluate((value) => window.typingFixture.emit({ kind: value.kind, payloadJson: JSON.stringify(value) }), event);
    await status.waitFor({ state: 'visible' });
    assert.equal(await status.getAttribute('aria-live'), 'polite');
    const messages = page.getByRole('log', { name: '聊天记录' }).getByRole('article');
    assert.equal(await messages.count(), 45);
    await page.getByLabel('消息', { exact: true }).fill('正在写的草稿');
    await page.getByRole('button', { name: '返回会话列表' }).click();
    assert.deepEqual(await page.evaluate(() => window.typingFixture.commands), [['dm:41:42', true], ['dm:41:42', false]]);
    await page.getByRole('button', { name: /Bob/ }).click();
    await header.getByText('私聊', { exact: true }).waitFor({ state: 'visible' });
    assert.equal(await page.getByLabel('消息', { exact: true }).inputValue(), '正在写的草稿');
    assert.equal(await messages.count(), 45);
  }, '?typing');
});

test('should display multiple group typists and clear them after leaving the group on mobile', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    const row = page.getByRole('button', { name: /成员验收群/ });
    await row.click();
    const header = page.getByRole('main', { name: '消息会话' }).locator('.chat-heading');
    await page.evaluate(() => {
      window.groupTypingFixture.emit('41', true);
      window.groupTypingFixture.emit('9007199254740993', true, '9007199254741199');
      window.groupTypingFixture.emit('9007199254740994', true);
      window.groupTypingFixture.emit('9007199254740993', true);
    });
    const both = header.getByText('2 人正在输入…', { exact: true });
    await both.waitFor();
    assert.equal(await both.getAttribute('aria-live'), 'polite');
    await page.evaluate(() => window.groupTypingFixture.emit('9007199254740993', false));
    await header.getByText('1 人正在输入…', { exact: true }).waitFor();
    await page.getByLabel('消息', { exact: true }).fill('群聊草稿');
    await page.getByRole('button', { name: '返回会话列表' }).click();
    assert.deepEqual(await page.evaluate(() => window.groupTypingFixture.calls),
      [['chat:9007199254741190', true], ['chat:9007199254741190', false]]);
    await row.click();
    await header.getByText('群聊', { exact: true }).waitFor();
    assert.equal(await page.getByLabel('消息', { exact: true }).inputValue(), '群聊草稿');
    await page.evaluate(() => {
      window.groupTypingFixture.emit('9007199254740994', true);
    });
    await header.getByText('1 人正在输入…', { exact: true }).waitFor();
    await page.evaluate(() => window.rosterFixture.revoke());
    await header.getByText(/正在输入/).waitFor({ state: 'hidden' });
    await row.waitFor({ state: 'detached' });
  }, '?group-roster&group-typing');
});

test('should show the confirmed pin order after returning to the mobile conversation list', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    const list = page.getByRole('navigation', { name: '会话列表' });
    const rows = list.getByRole('button');
    await list.getByRole('button', { name: /Carol/ }).click();
    const pin = page.getByRole('button', { name: '置顶会话' });
    await pin.focus();
    await page.keyboard.press('Enter');
    await page.getByRole('button', { name: '取消置顶' }).waitFor();
    await page.getByRole('button', { name: '返回会话列表' }).click();
    await rows.first().getByRole('img', { name: '已置顶' }).waitFor();
    assert.match(await rows.first().textContent(), /Carol/);
    await rows.first().click();
    await page.getByRole('button', { name: '取消置顶' }).click();
    await page.getByRole('button', { name: '置顶会话' }).waitFor();
    await page.getByRole('button', { name: '返回会话列表' }).click();
    assert.match(await rows.first().textContent(), /Bob/);
  }, '?pin-dialog');
});

test('should pin an ordinary group by keyboard and preserve its draft on mobile', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    const list = page.getByRole('navigation', { name: '会话列表' });
    const rows = list.getByRole('button');
    assert.match(await rows.first().textContent(), /Bob/);
    await list.getByRole('button', { name: /成员验收群/ }).click();
    await page.getByLabel('消息', { exact: true }).fill('保留群草稿');
    await page.getByRole('button', { name: '置顶会话' }).press('Enter');
    await page.getByRole('button', { name: '取消置顶' }).waitFor();
    await page.getByRole('button', { name: '返回会话列表' }).click();
    await rows.first().getByRole('img', { name: '已置顶' }).waitFor();
    assert.match(await rows.first().textContent(), /成员验收群/);
    await rows.first().click();
    assert.equal(await page.getByLabel('消息', { exact: true }).inputValue(), '保留群草稿');
    await page.getByRole('button', { name: '取消置顶' }).press('Enter');
    await page.getByRole('button', { name: '置顶会话' }).waitFor();
    await page.getByRole('button', { name: '返回会话列表' }).click();
    assert.match(await rows.first().textContent(), /Bob/);
    await page.evaluate(() => window.rosterFixture.revoke());
    await list.getByRole('button', { name: /成员验收群/ }).waitFor({ state: 'detached' });
  }, '?group-roster&pin-group');
});

test('should preserve the manual unread mark in the mobile list after revisiting the conversation', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    const row = page.getByRole('navigation', { name: '会话列表' }).getByRole('button', { name: /Bob/ });
    await row.click();
    const mark = page.getByRole('button', { name: '标为未读', exact: true });
    await mark.focus();
    await page.keyboard.press('Enter');
    const clear = page.getByRole('button', { name: '取消未读标记' });
    await clear.waitFor();
    await page.getByRole('button', { name: '返回会话列表' }).click();
    await row.getByRole('img', { name: '已标为未读' }).waitFor();
    assert.equal(await row.getByLabel(/条未读/).count(), 0);
    await row.click();
    await clear.click();
    await mark.waitFor();
    await page.getByRole('button', { name: '返回会话列表' }).click();
    await row.getByRole('img', { name: '已标为未读' }).waitFor({ state: 'hidden' });
  }, '?manual-unread');
});

test('should let a mobile user choose a forward target by username and submit both privacy options', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    const list = page.getByRole('navigation', { name: '会话列表' });
    await list.getByRole('button', { name: /Bob/ }).click();
    const draft = page.getByLabel('消息', { exact: true });
    await draft.fill('继续写的草稿');
    await page.getByRole('log', { name: '聊天记录' }).getByRole('article').filter({ hasText: '消息 44' })
      .getByRole('button', { name: '转发这条消息' }).click();
    const dialog = page.getByRole('dialog', { name: '转发消息' });
    await dialog.getByRole('searchbox', { name: '筛选转发目标' }).fill('@carol00000000043');
    await dialog.getByRole('checkbox', { name: '隐藏原作者' }).check();
    await dialog.getByRole('checkbox', { name: '移除附件说明' }).check();
    await dialog.getByRole('button', { name: /转发到 Carol/ }).focus();
    await page.keyboard.press('Enter');
    await dialog.waitFor({ state: 'hidden' });
    const [forward] = await page.evaluate(() => window.forwardFixture);
    assert.deepEqual(forward.source, { conversation: 'dm:41:42', authorId: '42', randomId: '9007199254741036',
      sequence: '9007199254741143', dropAuthor: true, dropCaption: true });
    assert.equal(forward.conversation, 'dm:41:43');
    assert.equal(await draft.inputValue(), '继续写的草稿');
  }, '?forward-flow&attachments');
});

test('should provide save, newline and cancel shortcuts to the focused message editor', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: /Bob/ }).click();
    const draft = page.getByRole('textbox', { name: '消息', exact: true });
    await draft.fill('原聊天草稿');
    const edit = page.getByRole('button', { name: '编辑这条消息', exact: true });
    await edit.press('Enter');
    const editor = page.getByRole('textbox', { name: '编辑消息正文' });
    assert.deepEqual(await editor.evaluate((field) => ({
      focused: field === document.activeElement,
      description: field.ariaDescribedByElements?.map((label) => label.textContent.trim()).join(' ') || null,
    })), { focused: true, description: 'Enter 保存 · Shift + Enter 换行 · Esc 取消' });
    await editor.fill('编辑内容');
    await editor.press('Shift+Enter');
    assert.equal(await editor.inputValue(), '编辑内容\n');
    await editor.press('Escape');
    await page.waitForFunction(() => document.activeElement?.id === 'message-draft');
    assert.equal(await draft.inputValue(), '原聊天草稿');
    assert.equal(await page.evaluate(() => window.editFixture.commands.length), 0);

    await edit.press('Enter');
    await editor.fill('修改后的正文');
    await editor.press('Enter');
    await page.waitForFunction(() => document.activeElement?.id === 'message-draft');
    assert.equal(await draft.inputValue(), '原聊天草稿');
    assert.deepEqual(await page.evaluate(() => window.editFixture.commands.map((command) => command.text)), ['修改后的正文']);
  }, '?text-edit');
});

test('should edit by keyboard, retain rejected edits and wait for authoritative readback in mobile chat', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: /Bob/ }).click();
    const draft = page.getByLabel('消息', { exact: true });
    const timeline = page.getByRole('log', { name: '聊天记录' });
    const message = timeline.getByRole('article', { name: '我发送的消息' });
    const editButton = message.getByRole('button', { name: '编辑这条消息' });
    await draft.fill('独立普通草稿');
    await editButton.click();
    const editor = page.getByRole('textbox', { name: '编辑消息正文' });
    await editor.fill('会被拒绝的版本');
    await editor.press('Escape');
    assert.equal(await draft.inputValue(), '独立普通草稿');
    assert.equal(await page.evaluate(() => window.editFixture.commands.length), 0);
    await editButton.click();
    await editor.fill('会被拒绝的版本');
    await editor.press('Enter');
    await message.getByText('等待编辑确认', { exact: true }).waitFor();
    const [first] = await page.evaluate(() => window.editFixture.commands);
    assert.deepEqual(first.target, { authorId: '41', randomId: '-9007199254740998', sequence: '9007199254741144' });
    assert.equal(first.conversation, 'dm:41:42');
    assert.equal(first.text, '会被拒绝的版本');
    await page.evaluate((id) => window.editFixture.reject(id), first.id);
    await message.getByRole('alert').filter({ hasText: '编辑未保存' }).waitFor();
    await message.getByRole('button', { name: '继续编辑' }).click();
    assert.equal(await editor.inputValue(), first.text);
    await editor.fill('最终正文');
    await editor.press('Shift+Enter');
    await editor.press('End');
    await editor.pressSequentially('第二行');
    await page.getByRole('button', { name: '保存修改' }).click();
    await message.getByText('等待编辑确认', { exact: true }).waitFor();
    const [, retry] = await page.evaluate(() => window.editFixture.commands);
    assert.notEqual(retry.id, first.id);
    assert.equal(retry.text, '最终正文\n第二行');
    await page.evaluate((id) => window.editFixture.confirm(id), retry.id);
    await message.getByText('正在同步编辑后的正文', { exact: true }).waitFor();
    assert.equal(await message.getByText('消息 45', { exact: true }).count(), 1);
    await page.evaluate((text) => window.editFixture.publish(text), retry.text);
    await message.getByText('已编辑', { exact: true }).waitFor();
    assert.equal(await message.getByText('正在同步编辑后的正文', { exact: true }).count(), 0);
    assert.equal(await draft.inputValue(), '独立普通草稿');
    assert.equal(await timeline.getByRole('article').count(), 45);
  }, '?text-edit');
});

test('should withdraw a group message with keyboard confirmation and retry only the original intent', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: /撤回验收群/ }).click();
    const timeline = page.getByRole('log', { name: '聊天记录' });
    const row = timeline.getByRole('article', { name: '我发送的消息' });
    const draft = page.getByRole('textbox', { name: '消息', exact: true });
    const action = row.getByRole('button', { name: '撤回这条消息', exact: true });
    const dialog = page.getByRole('dialog', { name: '撤回消息', exact: true });
    const submit = dialog.getByRole('button', { name: '确认撤回', exact: true });
    await draft.fill('先写着的群消息');
    await action.click();
    await page.waitForFunction(() => document.activeElement?.textContent === '取消');
    await page.keyboard.press('Escape');
    await dialog.waitFor({ state: 'hidden' });
    assert.equal(await page.evaluate(() => window.retractionFixture.commands.length), 0);

    await action.click();
    await submit.focus();
    await page.keyboard.press('Enter');
    await dialog.getByRole('alert').waitFor();
    await submit.click();
    await row.getByText('等待撤回确认', { exact: true }).waitFor();
    const [first, duplicate] = await page.evaluate(() => window.retractionFixture.commands);
    assert.equal(first.conversation, 'chat:9007199254741190');
    assert.deepEqual(first.target, { authorId: '41', randomId: '-9007199254740999', sequence: '9007199254741144' });
    assert.deepEqual(duplicate, first);
    await page.evaluate((id) => window.retractionFixture.reject(id), first.id);
    await row.getByRole('alert').filter({ hasText: '没有撤回权限' }).waitFor();
    await action.click();
    await submit.click();
    await row.getByText('等待撤回确认', { exact: true }).waitFor();
    const [, , retry] = await page.evaluate(() => window.retractionFixture.commands);
    assert.notEqual(retry.id, first.id);
    assert.deepEqual(retry.target, first.target);
    await page.evaluate((id) => window.retractionFixture.confirm(id), retry.id);
    await row.getByText('正在同步撤回状态', { exact: true }).waitFor();
    assert.equal(await row.getByText('消息 45', { exact: true }).count(), 1);
    await page.evaluate(() => window.retractionFixture.publish());
    await row.getByText('消息已撤回', { exact: true }).waitFor();
    assert.equal(await row.getByRole('button').count(), 0);
    assert.equal(await draft.inputValue(), '先写着的群消息');
    assert.equal(await timeline.getByRole('article').count(), 45);
  }, '?retraction');
});

test('should keep keyboard focus in a group member confirmation and restore it when cancelled', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    page.setDefaultTimeout(8000);
    await page.getByRole('button', { name: /成员验收群/ }).click();
    await page.getByRole('button', { name: '群成员', exact: true }).click();
    const dialog = page.getByRole('dialog', { name: '群成员' });
    const confirmation = dialog.getByRole('group', { name: '确认群成员操作' });
    const cancel = confirmation.getByRole('button', { name: '取消', exact: true });
    const submit = confirmation.getByRole('button', { name: '确认操作', exact: true });
    const focused = (control) => control.evaluate((element) => element === document.activeElement);

    const remove = dialog.getByRole('button', { name: '移除 Bob', exact: true });
    await remove.press('Enter');
    await cancel.waitFor();
    assert.equal(await focused(cancel), true, 'The default focus must be on the safe action');
    await page.keyboard.press('Escape');
    await confirmation.waitFor({ state: 'detached' });
    assert.equal(await dialog.isVisible(), true);
    assert.equal(await focused(remove), true);

    await dialog.getByRole('button', { name: '邀请成员', exact: true }).press('Enter');
    const search = dialog.getByRole('searchbox', { name: '搜索要邀请的用户' });
    await search.fill('c000000000000012');
    await search.press('Enter');
    const candidate = dialog.getByRole('button', { name: '邀请 Carol', exact: true });
    await candidate.press('Enter');
    await cancel.waitFor();
    assert.equal(await focused(cancel), true);
    await page.keyboard.press('Enter');
    await confirmation.waitFor({ state: 'detached' });
    assert.equal(await focused(search), true);
    assert.equal(await search.inputValue(), 'c000000000000012');
    assert.deepEqual(await page.evaluate(() => window.rosterFixture.calls), []);

    await search.press('ArrowDown');
    assert.equal(await focused(candidate), true);
    await page.keyboard.press('Enter');
    await cancel.waitFor();
    assert.equal(await focused(cancel), true);
    await page.keyboard.press('Tab');
    assert.equal(await focused(submit), true);
    await page.keyboard.press('Enter');
    await dialog.getByText('正在核对服务端群成员名单。').waitFor();
    assert.equal(await focused(dialog.getByRole('button', { name: '关闭', exact: true })), true);
    const [request] = await page.evaluate(() => window.rosterFixture.calls);
    assert.equal(request.userId, '9007199254741994');
    assert.equal(request.action, 'invite');
    assert.equal((await page.evaluate(() => window.rosterFixture.calls)).length, 1);
  }, '?group-roster');
});

test('should manage a mobile group roster from confirmed revisions and close it on revocation', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: /成员验收群/ }).click();
    await page.getByRole('button', { name: '群成员', exact: true }).click();
    const dialog = page.getByRole('dialog', { name: '群成员' });
    const list = dialog.getByRole('list', { name: '当前群成员' });
    await list.getByText('Bob', { exact: true }).waitFor();
    await dialog.getByRole('button', { name: '邀请成员', exact: true }).click();
    const search = dialog.getByRole('searchbox', { name: '搜索要邀请的用户' });
    await search.fill('c000000000000012');
    await search.press('Enter');
    await dialog.getByRole('button', { name: '邀请 Carol', exact: true }).click();
    assert.deepEqual(await page.evaluate(() => window.rosterFixture.calls), []);
    await dialog.getByRole('button', { name: '确认操作' }).click();
    await dialog.getByText('正在核对服务端群成员名单。').waitFor();
    assert.equal(await list.getByText('Carol', { exact: true }).count(), 0);
    const [invite] = await page.evaluate(() => window.rosterFixture.calls);
    assert.deepEqual(invite, { id: '018f9bea-39c8-7c3a-b27a-e11388c4db65', conversation: '9007199254741190', userId: '9007199254741994', action: 'invite' });
    await page.keyboard.press('Escape');
    await dialog.waitFor({ state: 'detached' });
    await page.getByRole('button', { name: '群成员', exact: true }).click();
    await dialog.getByText('正在核对服务端群成员名单。').waitFor();
    assert.deepEqual(await page.evaluate(() => window.rosterFixture.calls), [invite]);
    await page.evaluate(({ action, userId }) => window.rosterFixture.publish(action, userId), invite);
    await list.getByText('Carol', { exact: true }).waitFor();
    await dialog.getByRole('button', { name: '移除 Carol', exact: true }).click();
    await dialog.getByRole('button', { name: '确认操作' }).click();
    await dialog.getByText('正在核对服务端群成员名单。').waitFor();
    assert.equal(await list.getByText('Carol', { exact: true }).count(), 1);
    const [, remove] = await page.evaluate(() => window.rosterFixture.calls);
    assert.notEqual(remove.id, invite.id);
    assert.deepEqual({ ...remove, id: invite.id }, { ...invite, action: 'remove' });
    await page.evaluate(({ action, userId }) => window.rosterFixture.publish(action, userId), remove);
    await list.getByText('Carol', { exact: true }).waitFor({ state: 'detached' });
    await page.evaluate(() => window.rosterFixture.revoke());
    await dialog.waitFor({ state: 'detached' });
    assert.equal(await page.getByRole('button', { name: '群成员' }).count(), 0);
  }, '?group-roster');
});

test('should open the confirmed new group while the previously displayed group loses membership', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.setViewportSize({ width: 1280, height: 900 });
    await openGroup(page, '成员验收群');
    const creating = createGroup(page, '研发交流', 'a000000000000012');
    await page.waitForFunction(() => typeof window.releaseCreatedGroup === 'function');
    await page.evaluate(() => window.rosterFixture.revoke());
    await page.getByRole('heading', { name: '成员验收群', exact: true }).waitFor({ state: 'detached' });
    await page.evaluate(() => window.releaseCreatedGroup());
    await creating;
    await page.getByRole('heading', { name: '研发交流', exact: true }).waitFor();
    assert.equal(await page.evaluate(() => window.creationFixture.length), 1);
  }, '?group-roster&create-group&commit-group&held-created-group');
});

test('should finish loading the active roster after a membership revocation in another group', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: /成员验收群/ }).click();
    const draft = page.getByRole('textbox', { name: '消息', exact: true });
    await draft.fill('当前群的草稿');
    await page.getByRole('button', { name: '群成员', exact: true }).click();
    const dialog = page.getByRole('dialog', { name: '群成员' });
    await page.waitForFunction(() => window.rosterFixture.initialReadWaiting);
    await page.evaluate(() => {
      window.rosterFixture.revokeOtherGroup();
      window.rosterFixture.releaseInitialRead();
    });
    const list = dialog.getByRole('list', { name: '当前群成员' });
    await list.getByText('Bob', { exact: true }).waitFor({ timeout: 5000 });
    await dialog.getByRole('button', { name: '关闭', exact: true }).click();
    await dialog.waitFor({ state: 'detached' });
    assert.equal(await page.getByRole('heading', { name: '成员验收群' }).isVisible(), true);
    assert.equal(await draft.inputValue(), '当前群的草稿');
  }, '?group-roster&group-roster-initial-race');
});

test('should apply a group role update that arrives before the first roster response', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: /成员验收群/ }).click();
    await page.getByRole('button', { name: '群成员', exact: true }).click();
    const dialog = page.getByRole('dialog', { name: '群成员' });
    await page.waitForFunction(() => window.rosterFixture.initialReadWaiting);
    await page.evaluate(() => window.rosterFixture.demoteCaller());
    const self = dialog.getByRole('listitem').filter({ hasText: 'Alice（你）' });
    await self.waitFor();
    assert.equal(await self.getByText('成员', { exact: true }).count(), 1,
      'the role update must invalidate the earlier admin roster');
    assert.equal(await dialog.getByRole('button', { name: '邀请成员', exact: true }).count(), 0);
    assert.deepEqual(await page.evaluate(() => window.rosterFixture.calls), []);
  }, '?group-roster&group-roster-initial-race');
});

test('should discard an unsubmitted invitation when the caller loses permission to invite', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: /成员验收群/ }).click();
    await page.getByRole('button', { name: '群成员', exact: true }).click();
    const dialog = page.getByRole('dialog', { name: '群成员' });
    const list = dialog.getByRole('list', { name: '当前群成员' });
    const self = list.getByRole('listitem').filter({ hasText: 'Alice（你）' });
    const invite = dialog.getByRole('button', { name: '邀请成员', exact: true });
    const search = dialog.getByRole('searchbox', { name: '搜索要邀请的用户' });
    const confirmation = dialog.getByRole('group', { name: '确认群成员操作' });
    const submit = confirmation.getByRole('button', { name: '确认操作' });
    await invite.click();
    await search.fill('c000000000000012');
    await search.press('Enter');
    await dialog.getByRole('button', { name: '邀请 Carol', exact: true }).press('Enter');
    await submit.focus();
    await page.evaluate(() => window.rosterFixture.setCallerRole('member'));
    await self.getByText('成员', { exact: true }).waitFor();
    assert.equal(await confirmation.count(), 0, 'an unauthorized, unsubmitted invitation must be discarded');
    await dialog.getByRole('alert').getByText('群成员或权限已变化，请重新选择。', { exact: true }).waitFor();
    const close = dialog.getByRole('button', { name: '关闭', exact: true });
    assert.equal(await close.evaluate((button) => document.activeElement === button), true);
    assert.deepEqual(await page.evaluate(() => window.rosterFixture.calls), []);

    await page.evaluate(() => window.rosterFixture.setCallerRole('admin'));
    await invite.waitFor();
    assert.equal(await confirmation.count(), 0);
    assert.equal(await search.count(), 0);
    await invite.click();
    await search.fill('c000000000000012');
    await search.press('Enter');
    await dialog.getByRole('button', { name: '邀请 Carol', exact: true }).press('Enter');
    await submit.press('Enter');
    await dialog.getByText('正在核对服务端群成员名单。').waitFor();
    const calls = await page.evaluate(() => window.rosterFixture.calls);
    assert.deepEqual(calls, [{ id: '018f9bea-39c8-7c3a-b27a-e11388c4db65', conversation: '9007199254741190',
      userId: '9007199254741994', action: 'invite' }]);
    await page.evaluate(() => window.rosterFixture.publish('invite', '9007199254741994'));
    await list.getByText('Carol', { exact: true }).waitFor();
  }, '?group-roster&group-roster-admin');
});

test('should recover the open roster from the next group update after a temporary read failure', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: /成员验收群/ }).click();
    await page.getByRole('button', { name: '群成员', exact: true }).click();
    const dialog = page.getByRole('dialog', { name: '群成员' });
    const list = dialog.getByRole('list', { name: '当前群成员' });
    await list.getByText('Bob', { exact: true }).waitFor();
    await page.evaluate(() => window.rosterFixture.failNextRead());
    const error = dialog.getByRole('alert').getByText('暂时无法读取群成员，请重试。', { exact: true });
    await error.waitFor();
    assert.equal(await list.count(), 0);
    assert.equal(await dialog.getByRole('button', { name: '邀请成员', exact: true }).count(), 0);
    await page.evaluate(() => window.rosterFixture.publish('invite', '9007199254741994'));
    await list.getByText('Carol', { exact: true }).waitFor({ timeout: 5_000 });
    assert.equal(await error.count(), 0);
    assert.deepEqual(await page.evaluate(() => window.rosterFixture.calls), []);
  }, '?group-roster');
});

test('should edit mobile group metadata and preserve a draft after another device renames it', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: /成员验收群/ }).click();
    await page.getByRole('button', { name: '群成员', exact: true }).click();
    const dialog = page.getByRole('dialog', { name: '群成员' });
    await dialog.getByRole('button', { name: '编辑群名称' }).click();
    const title = dialog.getByRole('textbox', { name: '群名称' });
    assert.equal(await title.evaluate((element) => element === document.activeElement), true);
    await title.fill('  群资料验收  ');
    await title.press('Enter');
    await dialog.getByText('群资料验收 · 2 人').waitFor();
    await dialog.getByRole('button', { name: '编辑群简介' }).click();
    await dialog.getByRole('textbox', { name: '群简介' }).fill('保留完整简介');
    await dialog.getByRole('button', { name: '保存群简介' }).click();
    await dialog.getByText('保留完整简介', { exact: true }).waitFor();
    await dialog.getByRole('button', { name: '编辑群名称' }).click();
    await title.fill('另一个名称');
    await page.evaluate(() => window.groupInfoFixture.publishTitle('其他设备已改名'));
    await dialog.getByText('其他设备已改名 · 2 人').waitFor();
    await title.press('Enter');
    await dialog.getByRole('alert').getByText('其他设备已更新此字段。请重新打开编辑。').waitFor();
    assert.equal(await title.inputValue(), '另一个名称');
    assert.deepEqual(await page.evaluate(() => window.groupInfoFixture.calls), [
      ['9007199254741190', 'title', '群资料验收'],
      ['9007199254741190', 'about', '保留完整简介'],
    ]);
    await page.keyboard.press('Escape');
    await page.getByRole('heading', { name: '其他设备已改名', exact: true }).waitFor();
  }, '?group-roster&group-info');
});

test('should retire a group metadata editor after confirmed permission loss and reopen from the current title', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    page.setDefaultTimeout(8000);
    await page.getByRole('button', { name: /成员验收群/ }).click();
    await page.getByRole('button', { name: '群成员', exact: true }).click();
    const dialog = page.getByRole('dialog', { name: '群成员' });
    const edit = dialog.getByRole('button', { name: '编辑群名称', exact: true });
    const title = dialog.getByRole('textbox', { name: '群名称', exact: true });
    const close = dialog.getByRole('button', { name: '关闭', exact: true });
    const draft = '降级前尚未提交的名称';
    await edit.press('Enter');
    await title.fill(draft);

    await page.evaluate(() => window.rosterFixture.failNextRead());
    await dialog.getByRole('alert').getByText('暂时无法读取群成员，请重试。', { exact: true }).waitFor();
    await page.evaluate(() => window.rosterFixture.setCallerRole('admin'));
    await title.waitFor();
    assert.equal(await title.inputValue(), draft, 'A temporary read error does not establish loss of edit permission');

    await title.focus();
    await page.evaluate(() => window.rosterFixture.setCallerRole('member'));
    await title.waitFor({ state: 'detached' });
    assert.equal(await close.evaluate((button) => document.activeElement === button), true,
      'Revoking edit permission must retain keyboard focus in the roster');
    await dialog.getByRole('alert').getByText('群资料编辑权限已变化。', { exact: true }).waitFor();
    assert.deepEqual(await page.evaluate(() => window.groupInfoFixture.calls), []);

    const current = '降级期间群主更新的名称';
    await page.evaluate((value) => window.groupInfoFixture.publishTitle(value), current);
    await dialog.getByText(`${current} · 2 人`, { exact: true }).waitFor();
    await page.evaluate(() => window.rosterFixture.setCallerRole('admin'));
    await edit.waitFor();
    assert.equal(await title.count(), 0, 'Restored permission requires a new edit choice');
    await edit.press('Enter');
    assert.equal(await title.inputValue(), current);
    await title.fill('重新获权后提交的名称');
    await title.press('Enter');
    await dialog.getByText('重新获权后提交的名称 · 2 人', { exact: true }).waitFor();
    assert.deepEqual(await page.evaluate(() => window.groupInfoFixture.calls), [['9007199254741190', 'title', '重新获权后提交的名称']]);
  }, '?group-roster&group-roster-admin&group-info');
});

test('should reconcile a committed group info save after revocation without reviving a retired editor', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    page.setDefaultTimeout(8000);
    await page.getByRole('button', { name: /成员验收群/ }).click();
    await page.getByRole('button', { name: '群成员', exact: true }).click();
    const dialog = page.getByRole('dialog', { name: '群成员' });
    const edit = dialog.getByRole('button', { name: '编辑群简介', exact: true });
    const editor = dialog.getByRole('textbox', { name: '群简介', exact: true });
    const permission = dialog.getByRole('alert').getByText('群资料编辑权限已变化。', { exact: true });
    const saved = '权限变化前服务端已保存的群简介';
    await edit.press('Enter');
    await editor.fill(saved);
    await page.evaluate(() => window.groupInfoFixture.delayReceipt());
    await dialog.getByRole('button', { name: '保存群简介', exact: true }).press('Enter');
    await page.waitForFunction(() => window.groupInfoFixture.receiptWaiting);

    await page.evaluate(() => window.rosterFixture.setCallerRole('member'));
    await permission.waitFor();
    await editor.waitFor({ state: 'detached' });
    await dialog.getByText(saved, { exact: true }).waitFor();

    await page.evaluate(() => window.rosterFixture.setCallerRole('admin'));
    await edit.waitFor();
    assert.equal(await edit.isDisabled(), true, 'Await the old save before opening a new editor');
    await page.evaluate(() => window.groupInfoFixture.loseReceipt());
    await edit.and(dialog.locator('button:enabled')).waitFor();
    assert.equal(await permission.isVisible(), true, 'The late transport error must not replace the current permission notice');
    assert.equal(await editor.count(), 0);
    await edit.press('Enter');
    assert.equal(await editor.inputValue(), saved);
    assert.deepEqual(await page.evaluate(() => window.groupInfoFixture.calls), [['9007199254741190', 'about', saved]]);
  }, '?group-roster&group-roster-admin&group-info');
});

test('should submit a mobile group reply using the exact committed target position', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: /成员验收群/ }).click();
    const original = page.getByRole('article').filter({ has: page.getByText('消息 45', { exact: true }) });
    await original.getByRole('button', { name: '回复这条消息' }).press('Enter');
    await page.getByRole('group', { name: '正在回复' }).getByText('消息 45', { exact: true }).waitFor();
    const draft = page.getByRole('textbox', { name: '消息', exact: true });
    assert.equal(await draft.evaluate((node) => node === document.activeElement), true);
    await draft.fill('群聊中的中文回复');
    await draft.press('Enter');
    await page.waitForFunction(() => window.groupReplyRequests.length === 1);
    assert.deepEqual(await page.evaluate(() => window.groupReplyRequests[0]), {
      conversation: 'chat:9007199254741190', id: '018f9bea-39c8-7c3a-b27a-e11388c4db65',
      target: '9007199254741144', text: '群聊中的中文回复',
    });
    await page.getByRole('group', { name: '正在回复' }).waitFor({ state: 'hidden' });
    assert.equal(await draft.inputValue(), '');
  }, '?group-roster&group-reply');
});

test('should focus the exact group message from a background notification without duplicating it', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: '开启消息通知' }).click();
    await page.getByRole('button', { name: '关闭消息通知' }).waitFor();
    await page.evaluate(() => {
      window.groupNotificationFixture.receive();
      window.groupNotificationFixture.receive();
    });
    assert.deepEqual(await page.evaluate(() => window.groupNotificationFixture.notifications.map(({ title }) => title)), ['你有一条新消息']);
    await page.evaluate(() => window.groupNotificationFixture.notifications[0].dispatchEvent(new Event('click', { cancelable: true })));
    await page.getByRole('heading', { name: '成员验收群', exact: true }).waitFor();
    const history = page.getByRole('log', { name: '聊天记录' });
    await history.getByText('消息 8', { exact: true }).waitFor();
    await page.waitForFunction(() => document.activeElement?.dataset.messageSequence === '9007199254741107');
    assert.equal(await history.getByText('消息 45', { exact: true }).count(), 0);
    await page.getByRole('button', { name: '返回最新' }).click();
    await history.getByText('消息 45', { exact: true }).waitFor();
    assert.equal(await page.evaluate(() => window.groupNotificationFixture.notifications[0].closed), true);
  }, '?group-roster&group-notifications');
});

test('should disarm notices in a second open tab when the same account disables them', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: '开启消息通知' }).click();
    await page.getByRole('button', { name: '关闭消息通知' }).waitFor();
    const other = await page.context().newPage();
    await other.goto(page.url());
    const enabled = other.getByRole('button', { name: '关闭消息通知' });
    await enabled.waitFor();
    await other.evaluate(() => window.groupNotificationFixture.receive());
    assert.equal(await other.evaluate(() => window.groupNotificationFixture.notifications.length), 1);

    await page.getByRole('button', { name: '关闭消息通知' }).click();
    const disabled = other.getByRole('button', { name: '开启消息通知' });
    await disabled.waitFor({ timeout: 5_000 });
    const state = await other.evaluate(() => {
      const fixture = window.groupNotificationFixture;
      fixture.notifications[0].dispatchEvent(new Event('click', { cancelable: true }));
      fixture.receive(1);
      return { closed: fixture.notifications[0].closed, count: fixture.notifications.length };
    });
    assert.deepEqual(state, { closed: true, count: 1 });
    assert.equal(await other.getByRole('heading', { name: '成员验收群', exact: true }).count(), 0);

    await page.getByRole('button', { name: '开启消息通知' }).click();
    await enabled.waitFor({ timeout: 5_000 });
    await other.evaluate(() => window.groupNotificationFixture.receive(2));
    assert.equal(await other.evaluate(() => window.groupNotificationFixture.notifications.length), 2);
  }, '?group-roster&group-notifications');
});

test('should stop notices across tabs before a failed push opt-out returns and retry after reload', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    const publicKey = `B${'A'.repeat(86)}`;
    let version = null;
    let enabled = false;
    let disables = 0;
    const firstRequest = Promise.withResolvers();
    const failFirst = Promise.withResolvers();
    await page.context().route('**/__notice-close-fixture', async (route) => {
      const operation = route.request().postDataJSON();
      if (operation.action === 'enable') {
        version = operation.version;
        enabled = true;
      }
      if (operation.action === 'disable') {
        assert.equal(operation.version, version);
        if (++disables === 1) {
          firstRequest.resolve();
          await failFirst.promise;
          enabled = false;
          return route.fulfill({ status: 503, json: {} });
        }
        enabled = false;
      }
      await route.fulfill({ json: { enabled, publicKey, version } });
    });
    const other = await page.context().newPage();
    try {
      await page.reload();
      const disable = page.getByRole('button', { name: '关闭消息通知' });
      await page.getByRole('button', { name: '开启消息通知' }).click();
      await disable.waitFor();
      await other.goto(page.url());
      await other.getByRole('button', { name: '关闭消息通知' }).waitFor();
      await Promise.all([page, other].map((tab) => tab.evaluate(() => window.groupNotificationFixture.receive())));

      await disable.click();
      await firstRequest.promise;
      await other.getByRole('button', { name: '开启消息通知' }).waitFor({ timeout: 5000 });
      assert.equal(enabled, true, 'Server still has the enrollment while its response is pending');
      for (const tab of [page, other]) {
        const state = await tab.evaluate(async () => {
          const fixture = window.groupNotificationFixture;
          fixture.notifications[0].dispatchEvent(new Event('click', { cancelable: true }));
          fixture.receive(1);
          const armed = !!await caches.match('/im/push-binding', { cacheName: 'mp-im-push-v1' });
          return { closed: fixture.notifications[0].closed, notices: fixture.notifications.length, armed };
        });
        assert.deepEqual(state, { closed: true, notices: 1, armed: false });
        assert.equal(await tab.getByRole('heading', { name: '成员验收群', exact: true }).count(), 0);
      }

      failFirst.resolve();
      await page.getByText('后台通知关闭还未确认，请重试。').waitFor();
      assert.equal(enabled, false, 'Server retired the binding before losing its receipt');
      await page.reload();
      const retry = page.getByRole('button', { name: '重试关闭后台通知' });
      await retry.click();
      await retry.waitFor({ state: 'detached' });
      await other.getByRole('button', { name: '重试关闭后台通知' }).waitFor({ state: 'detached' });
      assert.equal(disables, 2);
      assert.equal(enabled, false);
      assert.equal(await page.evaluate(() => window.groupNotificationFixture.unsubscribed), true);
    } finally {
      failFirst.resolve();
      await other.close();
    }
  }, '?group-roster&group-notifications&push-disable-pending');
});

test('should show and acknowledge multiple private arrivals while another profile holds the dialog list', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: /Bob/ }).click();
    const draft = page.getByRole('textbox', { name: '消息', exact: true });
    await draft.fill('目录等待时保留的草稿');
    const timeline = page.getByRole('log', { name: '聊天记录' });
    await timeline.evaluate((element) => { element.scrollTop = element.scrollHeight; element.dispatchEvent(new Event('scroll')); });
    await page.evaluate(() => window.directoryRefreshFixture.hold());
    for (const text of ['目录未完成时收到的第一条', '目录未完成时收到的第二条']) {
      const sequence = await page.evaluate((message) => window.directoryRefreshFixture.receive(message), text);
      await page.waitForFunction(() => typeof window.directoryRefreshFixture.reject === 'function');
      await timeline.getByText(text, { exact: true }).waitFor({ timeout: 7_000 });
      await page.waitForFunction((position) => window.directoryRefreshFixture.reads.some(([conversation, sequence]) =>
        conversation === 'dm:41:42' && sequence === position), sequence);
    }
    assert.deepEqual(await page.evaluate(() => window.directoryRefreshFixture.unrenderedReads), []);
    await page.evaluate(() => window.directoryRefreshFixture.fail());
    await page.getByRole('alert').getByText('消息操作失败，请重试。').waitFor();
    assert.equal(await draft.inputValue(), '目录等待时保留的草稿');
    await page.evaluate(() => window.directoryRefreshFixture.recover());
    await page.getByRole('button', { name: '重新加载' }).click();
    await page.getByRole('button', { name: '返回会话列表' }).click();
    const list = page.getByRole('navigation', { name: '会话列表' });
    await list.getByRole('button', { name: /Carol/ }).waitFor();
    assert.equal(await list.getByRole('button', { name: /Bob/ }).getByLabel('1 条未读').count(), 0);
  }, '?directory-refresh');
});

test('should restore the latest authorized conversation and clear a withdrawn notification locator', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: /成员验收群/ }).waitFor();
    const address = await page.evaluate(async () => {
      const fixture = window.groupNotificationFixture;
      const address = await fixture.address();
      fixture.withdraw();
      history.pushState(null, '', address);
      window.dispatchEvent(new PopStateEvent('popstate'));
      return address;
    });
    await page.getByRole('heading', { name: '成员验收群', exact: true }).waitFor();
    const history = page.getByRole('log', { name: '聊天记录' });
    await history.getByText('消息 45', { exact: true }).waitFor();
    assert.equal(await history.getByText('消息 8', { exact: true }).count(), 0);
    assert.deepEqual(await page.evaluate(() => window.groupNotificationFixture.historyReads.slice(0, 2)), [
      { around: '9007199254741107', limit: 50 }, { limit: 50 },
    ]);
    const url = new URL(page.url());
    assert.equal(url.pathname, address.split('#')[0]);
    assert.equal(url.hash, '', 'The latest conversation must not retain a withdrawn message locator');
  }, '?group-roster&group-notifications&notification-address');
});

test('should focus the desktop conversation list without replacing an open notification locator', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.setViewportSize({ width: 1280, height: 844 });
    await page.getByRole('button', { name: /成员验收群/ }).waitFor();
    const address = await page.evaluate(async () => {
      const target = await window.groupNotificationFixture.address();
      history.pushState(null, '', target);
      window.dispatchEvent(new PopStateEvent('popstate'));
      return location.href;
    });
    const timeline = page.getByRole('log', { name: '聊天记录' });
    await timeline.getByText('消息 8', { exact: true }).waitFor();
    await page.waitForFunction(() => document.activeElement?.dataset.messageSequence === '9007199254741107');
    const before = await page.evaluate(() => ({ entries: history.length, requests: window.groupNotificationFixture.historyReads.length }));
    await page.getByRole('link', { name: '跳转到会话列表' }).press('Enter');
    await page.waitForFunction(() => document.activeElement?.id === 'conversation-list');
    assert.equal(page.url(), address, 'Focusing the list must preserve the notification message coordinate');
    assert.deepEqual(await page.evaluate(() => ({ entries: history.length, requests: window.groupNotificationFixture.historyReads.length })), before);
    assert.equal(await timeline.getByText('消息 45', { exact: true }).count(), 0);
  }, '?group-roster&group-notifications&notification-address');
});

/** Exercises directory query boundaries, IME submission and accessible same-name choices. */
async function selectGroupSearchResult(page, dialog, searchName, buttonName) {
  const search = dialog.getByRole('searchbox', { name: searchName });
  const submit = dialog.getByRole('button', { name: '搜索', exact: true });
  const tooLong = '🧪'.repeat(65);
  await search.fill(tooLong);
  assert.equal(await search.inputValue(), tooLong);
  assert.equal(await submit.isDisabled(), true);
  await search.press('Enter');
  assert.deepEqual(await page.evaluate(() => window.groupSearchRequests), []);

  const query = '🧪'.repeat(64);
  const padded = ` ${query} `;
  await search.fill(padded);
  assert.equal(await search.inputValue(), padded);
  await search.dispatchEvent('compositionstart');
  await search.press('Enter');
  assert.deepEqual(await page.evaluate(() => window.groupSearchRequests), []);
  await search.dispatchEvent('compositionend');
  await search.press('Enter');
  const options = dialog.getByRole('button', { name: buttonName, exact: true });
  const first = options.filter({ hasText: '@a000000000000012' });
  const target = options.filter({ hasText: '@c000000000000012' });
  await first.waitFor();
  await target.waitFor();
  assert.equal(await target.evaluate((element) => {
    const description = element.getAttribute('aria-describedby');
    return description ? document.getElementById(description)?.textContent : null;
  }), '@c000000000000012');
  await search.press('ArrowUp');
  assert.equal(await target.evaluate((element) => document.activeElement === element), true);
  await page.keyboard.press('Enter');
  assert.deepEqual(await page.evaluate(() => window.groupSearchRequests), [query]);
  return { search, first };
}

test('should use the full Unicode query and select a same-name initial group member by keyboard', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: '新建群聊', exact: true }).click();
    const dialog = page.getByRole('dialog', { name: '新建群聊' });
    await dialog.getByLabel('群名称').fill('研发交流');
    const { search, first } = await selectGroupSearchResult(page, dialog, '搜索群成员', '添加 同名联系人');
    await dialog.getByRole('list', { name: '已选群成员' }).getByText('@c000000000000012', { exact: true }).waitFor();
    await search.press('ArrowUp');
    assert.equal(await first.evaluate((element) => document.activeElement === element), true);
    await dialog.getByRole('button', { name: '创建群聊', exact: true }).click();
    await dialog.getByRole('alert').filter({ hasText: '暂未确认群聊是否已创建' }).waitFor();
    const [firstRequest] = await page.evaluate(() => window.creationFixture);
    assert.deepEqual(firstRequest.memberIds, ['9007199254741994']);
  }, '?create-group&group-search');
});

test('should use the full Unicode query and invite only the selected same-name account', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: /成员验收群/ }).click();
    await page.getByRole('button', { name: '群成员', exact: true }).click();
    const dialog = page.getByRole('dialog', { name: '群成员' });
    await dialog.getByRole('button', { name: '邀请成员' }).click();
    await selectGroupSearchResult(page, dialog, '搜索要邀请的用户', '邀请 同名联系人');
    const confirmation = dialog.getByRole('group', { name: '确认群成员操作' });
    await confirmation.getByText('@c000000000000012', { exact: true }).waitFor();
    assert.deepEqual(await page.evaluate(() => window.rosterFixture.calls), []);
    await confirmation.getByRole('button', { name: '确认操作' }).click();
    await dialog.getByText('正在核对服务端群成员名单。').waitFor();
    const [invitation] = await page.evaluate(() => window.rosterFixture.calls);
    assert.equal(invitation.action, 'invite');
    assert.equal(invitation.userId, '9007199254741994');
  }, '?group-roster&group-search');
});

test('should drive the group acceptance helpers through creation and invitation controls', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    page.setDefaultTimeout(7_000);
    await createGroup(page, '研发交流', 'a000000000000012');
    const [creation] = await page.evaluate(() => window.creationFixture);
    assert.equal(creation.title, '研发交流');
    assert.deepEqual(creation.memberIds, ['9007199254740994']);
  }, '?create-group&commit-group');
  await withMobileChat(async (page) => {
    page.setDefaultTimeout(7_000);
    await openGroup(page, '成员验收群');
    const roster = await openGroupMembers(page);
    await inviteGroupMember(roster, 'c000000000000012');
    assert.equal(await groupMember(roster, 'c000000000000012').getByText('成员', { exact: true }).count(), 1);
    const [invitation] = await page.evaluate(() => window.rosterFixture.calls);
    assert.equal(invitation.userId, '9007199254741994');
    assert.equal(invitation.action, 'invite');
  }, '?group-roster&commit-group');
});

test('should restore a mobile group request after reload and keep it isolated from another account', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    const action = page.getByRole('button', { name: '新建群聊', exact: true });
    await action.focus();
    await page.keyboard.press('Enter');
    const dialog = page.getByRole('dialog', { name: '新建群聊' });
    await dialog.getByLabel('群名称').fill('研发交流');
    const search = dialog.getByRole('searchbox', { name: '搜索群成员' });
    await search.fill('a000000000000012');
    await search.press('Enter');
    await dialog.getByRole('button', { name: '添加 周同事' }).click();
    await dialog.getByRole('button', { name: '创建群聊', exact: true }).click();
    await dialog.getByRole('alert').filter({ hasText: '暂未确认群聊是否已创建' }).waitFor();
    const [first] = await page.evaluate(() => window.creationFixture);
    assert.deepEqual(first.memberIds, ['9007199254740994']);
    assert.deepEqual(first.recorded, { id: first.id, title: '研发交流', memberIds: first.memberIds });

    await page.evaluate(() => sessionStorage.setItem('group-fixture-user', '43'));
    await page.reload();
    await action.waitFor();
    assert.equal(await page.getByRole('button', { name: '继续创建群聊' }).count(), 0);
    assert.deepEqual(await page.evaluate(() => window.creationFixture), []);
    await page.evaluate(() => sessionStorage.removeItem('group-fixture-user'));
    await page.reload();
    await page.getByRole('button', { name: '继续创建群聊' }).click();
    await dialog.getByText('已保存包含 1 位成员的创建请求。').waitFor();
    await dialog.getByRole('button', { name: '重试创建' }).click();
    await dialog.waitFor({ state: 'hidden' });
    const [retry] = await page.evaluate(() => window.creationFixture);
    assert.deepEqual(retry, first);
    await page.getByRole('heading', { name: '研发交流', exact: true }).waitFor();
    await page.reload();
    await action.waitFor();
    assert.equal(await page.getByRole('button', { name: '继续创建群聊' }).count(), 0);
  }, '?create-group');
});

test('should use the mobile group reaction picker by keyboard and keep counts authoritative', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: /回应验收群/ }).click();
    const timeline = page.getByRole('log', { name: '聊天记录' });
    const row = timeline.getByRole('article', { name: '收到的消息' }).filter({ has: page.getByText('消息 45', { exact: true }) });
    const trigger = row.getByRole('button', { name: '回应这条消息' });
    await trigger.focus();
    await page.keyboard.press('Enter');
    const picker = row.getByRole('group', { name: '选择回应表情' });
    await picker.waitFor();
    await page.keyboard.press('Escape');
    await picker.waitFor({ state: 'hidden' });
    assert.ok(await trigger.evaluate((button) => button === document.activeElement));
    assert.deepEqual(await page.evaluate(() => window.reactionFixture.commands), []);

    await page.keyboard.press('Enter');
    const firstChoice = picker.getByRole('button', { name: '添加回应 👍' });
    await firstChoice.waitFor();
    assert.ok(await firstChoice.evaluate((button) => button === document.activeElement));
    await page.keyboard.press('Enter');
    await row.getByText('等待回应确认', { exact: true }).waitFor();
    const [first] = await page.evaluate(() => window.reactionFixture.commands);
    assert.equal(first.conversation, 'chat:9007199254741190');
    assert.deepEqual(first.target, { authorId: '42', randomId: '9007199254741037', sequence: '9007199254741144' });
    assert.equal(first.emoji, '👍');
    assert.equal(first.remove, false);
    await page.evaluate((id) => window.reactionFixture.reject(id), first.id);
    await row.getByRole('button', { name: '重试回应' }).click();
    await row.getByText('等待回应确认', { exact: true }).waitFor();
    const [, retry] = await page.evaluate(() => window.reactionFixture.commands);
    assert.notEqual(retry.id, first.id);
    assert.deepEqual({ ...retry, id: first.id }, first);
    await page.evaluate((id) => window.reactionFixture.confirm(id), retry.id);
    await row.getByText('正在同步回应', { exact: true }).waitFor();
    const chip = row.getByRole('button', { name: '移除回应 👍，2 人' });
    assert.equal(await chip.count(), 0);
    await page.evaluate(() => window.reactionFixture.publish());
    await chip.waitFor();
    assert.equal(await chip.getAttribute('aria-pressed'), 'true');
    assert.equal(await timeline.getByRole('article').count(), 45);
  }, '?reactions');
});

test('should_select_and_drop_files_then_show_each_committed_mobile_attachment', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: /Bob/ }).click();
    const picker = page.waitForEvent('filechooser');
    await page.getByRole('button', { name: '添加附件' }).click();
    await (await picker).setFiles({ name: '选择.txt', mimeType: 'text/plain', buffer: Buffer.from('picked') });
    const textarea = page.getByRole('textbox', { name: '消息', exact: true });
    await textarea.fill('附件说明');
    await page.getByRole('button', { name: '发送附件' }).click();
    const history = page.getByRole('log', { name: '聊天记录' });
    await history.getByText('选择.txt', { exact: true }).waitFor();
    await history.getByText('附件说明', { exact: true }).waitFor();
    assert.equal(await textarea.inputValue(), '');
    await textarea.evaluate((element) => {
      const transfer = new DataTransfer();
      transfer.items.add(new File(['dropped'], '拖入.txt', { type: 'text/plain' }));
      element.dispatchEvent(new DragEvent('drop', { bubbles: true, cancelable: true, dataTransfer: transfer }));
    });
    await page.getByRole('button', { name: '发送附件' }).click();
    await history.getByText('拖入.txt', { exact: true }).waitFor();
    assert.equal(await history.getByText('选择.txt', { exact: true }).count(), 1);
    assert.equal(await history.evaluate((element) => element.scrollWidth <= element.clientWidth), true);
  }, '?send-attachments');
});

test('should identify rejected size limits in a mixed attachment selection and keep the accepted files', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: /Bob/ }).click();
    const draft = page.getByRole('textbox', { name: '消息', exact: true });
    const staged = page.getByRole('list', { name: '待发送附件' });
    await draft.fill('批量选择的草稿');
    const picker = page.waitForEvent('filechooser');
    await page.getByRole('button', { name: '添加附件' }).click();
    await (await picker).setFiles([
      { name: '可上传.txt', mimeType: 'text/plain', buffer: Buffer.from('one') },
      { name: '空文件.txt', mimeType: 'text/plain', buffer: Buffer.alloc(0) },
    ]);
    const notice = page.getByRole('status').filter({ hasText: '空文件.txt' });
    await notice.waitFor({ timeout: 5000 });
    assert.match(await notice.innerText(), /大于 0 B 且不超过 32 MiB/);
    await staged.getByText('可上传.txt', { exact: true }).waitFor();
    assert.equal(await staged.getByRole('listitem').count(), 1);

    await draft.evaluate((element) => {
      const transfer = new DataTransfer();
      transfer.items.add(new File([new Uint8Array(32 * 1024 * 1024 + 1)], '过大.bin'));
      element.dispatchEvent(new ClipboardEvent('paste', { bubbles: true, cancelable: true, clipboardData: transfer }));
    });
    await page.getByRole('status').filter({ hasText: '过大.bin' }).waitFor();
    assert.equal(await notice.count(), 0);
    assert.equal(await staged.getByRole('listitem').count(), 1);
    const nextPicker = page.waitForEvent('filechooser');
    await page.getByRole('button', { name: '添加附件' }).click();
    await (await nextPicker).setFiles({ name: '随后选择.txt', mimeType: 'text/plain', buffer: Buffer.from('two') });
    await staged.getByText('随后选择.txt', { exact: true }).waitFor();
    assert.equal(await page.getByRole('status').filter({ hasText: '过大.bin' }).count(), 0);
    assert.equal(await staged.getByRole('listitem').count(), 2);
    assert.equal(await draft.inputValue(), '批量选择的草稿');
  }, '?send-attachments');
});

test('should stage a clipboard FileList once even when the clipboard item list is missing', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: /Bob/ }).click();
    const draft = page.getByRole('textbox', { name: '消息', exact: true });
    const staged = page.getByRole('list', { name: '待发送附件' });
    await draft.fill('粘贴前的草稿');
    const cancelled = await draft.evaluate((element) => {
      const transfer = new DataTransfer();
      transfer.items.add(new File(['file only'], '文件列表.bin', { type: 'application/octet-stream' }));
      Object.defineProperty(transfer, 'items', { value: undefined });
      return !element.dispatchEvent(new ClipboardEvent('paste', { bubbles: true, cancelable: true, clipboardData: transfer }));
    });
    assert.equal(cancelled, true, 'A usable FileList must be handled as an attachment paste');
    await staged.getByText('文件列表.bin', { exact: true }).waitFor();

    const outcomes = await draft.evaluate((element) => {
      const both = new DataTransfer();
      both.items.add(new File(['one entry'], '两种表示.bin', { type: 'application/octet-stream' }));
      const text = new DataTransfer();
      text.setData('text/plain', '普通文字');
      const paste = (clipboardData) => element.dispatchEvent(new ClipboardEvent('paste', { bubbles: true, cancelable: true, clipboardData }));
      return [paste(both), paste(text)];
    });
    assert.deepEqual(outcomes, [false, true]);
    assert.equal(await staged.getByRole('listitem').count(), 2);
    assert.equal(await staged.getByText('两种表示.bin', { exact: true }).count(), 1);
    assert.equal(await draft.inputValue(), '粘贴前的草稿');
    await staged.getByRole('listitem').filter({ hasText: '文件列表.bin' }).getByRole('button', { name: '发送附件' }).click();
    const history = page.getByRole('log', { name: '聊天记录' });
    const sent = history.getByRole('article').filter({ hasText: '文件列表.bin' });
    await sent.getByText('粘贴前的草稿', { exact: true }).waitFor();
    assert.equal(await sent.getByText('9 B', { exact: true }).count(), 1);
    assert.equal(await sent.count(), 1);
    assert.equal(await staged.getByRole('listitem').count(), 1);
    assert.equal(await staged.getByText('两种表示.bin', { exact: true }).count(), 1);
  }, '?send-attachments');
});

test('should retry or remove an uploaded attachment when the SDK confirms it was not queued', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: /Bob/ }).click();
    const picker = page.waitForEvent('filechooser');
    await page.getByRole('button', { name: '添加附件' }).click();
    const files = ['重试同一文件.bin', '移除未提交文件.bin'];
    await (await picker).setFiles(files.map((name) => ({ name, mimeType: 'application/octet-stream', buffer: Buffer.from([1, 2, 3]) })));
    const draft = page.getByRole('textbox', { name: '消息', exact: true });
    const staged = page.getByRole('list', { name: '待发送附件' });
    const first = staged.getByRole('listitem').filter({ hasText: files[0] });
    const second = staged.getByRole('listitem').filter({ hasText: files[1] });
    const status = '附件未提交，可以重试或移除。';
    const caption = '原本的附件附言';
    await draft.fill(caption);
    await first.getByRole('button', { name: '发送附件' }).press('Enter');
    await first.getByText(status, { exact: true }).waitFor();
    assert.equal(await first.getByRole('button', { name: '移除附件' }).isEnabled(), true);
    assert.equal(await draft.inputValue(), caption);

    const newDraft = '另写的独立长草稿'.repeat(150);
    await draft.fill(newDraft);
    await first.getByRole('button', { name: '重试附件' }).press('Enter');
    await first.waitFor({ state: 'detached' });
    const history = page.getByRole('log', { name: '聊天记录' });
    await history.getByText(files[0], { exact: true }).waitFor();
    assert.equal(await history.getByText(caption, { exact: true }).count(), 1);
    assert.equal(await draft.inputValue(), newDraft);

    await draft.fill('移除时保留的草稿');
    await second.getByRole('button', { name: '发送附件' }).press('Enter');
    await second.getByText(status, { exact: true }).waitFor();
    await second.getByRole('button', { name: '移除附件' }).press('Enter');
    await staged.waitFor({ state: 'hidden' });
    assert.equal(await draft.inputValue(), '移除时保留的草稿');
    assert.equal(await history.getByText(files[1], { exact: true }).count(), 0);

    const { uploads, submissions } = await page.evaluate(() => window.attachmentSendFixture);
    assert.equal(uploads.length, 2);
    assert.deepEqual(submissions, [
      { ...uploads[0], caption }, { ...uploads[0], caption }, { ...uploads[1], caption: '移除时保留的草稿' },
    ]);
  }, '?send-attachments&attachment-not-ready');
});

test('should recover a pasted attachment after upload interruption and an uncertain submission in mobile chat', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    const list = page.getByRole('navigation', { name: '会话列表' });
    const bob = list.getByRole('button', { name: /Bob/ });
    const carol = list.getByRole('button', { name: /Carol/ });
    const draft = page.getByRole('textbox', { name: '消息', exact: true });
    const staged = page.getByRole('list', { name: '待发送附件' });
    await bob.click();
    await draft.fill('初始说明');
    assert.equal(await draft.evaluate((element) => {
      const clipboardData = new DataTransfer();
      clipboardData.items.add(new File(['12345678'], '粘贴重试.bin', { type: 'application/octet-stream' }));
      return !element.dispatchEvent(new ClipboardEvent('paste', { bubbles: true, cancelable: true, clipboardData }));
    }), true);
    const status = staged.getByRole('status');
    const announcedBeforeUpload = await status.count() ? await status.elementHandle() : null;
    await staged.getByRole('button', { name: '发送附件' }).press('Enter');
    await status.getByText('附件上传中断', { exact: true }).waitFor();
    assert.deepEqual({
      liveRegionRetained: !!announcedBeforeUpload && await status.evaluate((node, original) => node === original, announcedBeforeUpload),
      fileInStatus: (await status.ariaSnapshot()).includes('粘贴重试.bin'),
      draftFocused: await draft.evaluate((element) => element === document.activeElement),
    }, { liveRegionRetained: true, fileInStatus: true, draftFocused: true });
    await announcedBeforeUpload?.dispose();
    await draft.fill('重试使用的说明');
    await staged.getByRole('button', { name: '重试附件' }).press('Enter');
    const progress = staged.getByRole('progressbar', { name: '粘贴重试.bin 上传进度' });
    await progress.waitFor();
    assert.equal(await progress.getAttribute('value'), '2');
    assert.equal(await draft.evaluate((element) => element === document.activeElement), true);

    await page.getByRole('button', { name: '返回会话列表' }).click();
    await carol.click();
    await draft.fill('Carol 的草稿');
    assert.equal(await staged.count(), 0);
    await page.evaluate(() => window.attachmentSendFixture.finishUpload());
    assert.equal(await draft.inputValue(), 'Carol 的草稿');
    await page.getByRole('button', { name: '返回会话列表' }).click();
    await bob.click();
    await staged.getByText('附件提交结果待确认').waitFor();
    assert.equal(await staged.getByRole('button', { name: '移除附件' }).count(), 0);
    assert.equal(await staged.getByRole('button', { name: '重试附件' }).count(), 1);
    const { uploads, submissions } = await page.evaluate(() => {
      const { uploads, submissions } = window.attachmentSendFixture;
      return { uploads, submissions };
    });
    assert.equal(uploads.length, 2);
    assert.deepEqual(uploads[0], uploads[1]);
    assert.deepEqual(submissions, [{ ...uploads[0], caption: '重试使用的说明' }]);

    await page.evaluate(() => window.attachmentSendFixture.confirm());
    const history = page.getByRole('log', { name: '聊天记录' });
    await history.getByText('粘贴重试.bin', { exact: true }).waitFor();
    assert.equal(await history.getByText('粘贴重试.bin', { exact: true }).count(), 1);
    assert.equal(await history.getByText('重试使用的说明', { exact: true }).count(), 1);
    assert.equal(await history.getByText('初始说明', { exact: true }).count(), 0);
    assert.equal(await staged.count(), 0);
  }, '?send-attachments&interrupted-attachment');
});

for (const [condition, query] of [['fails', 'failed-attachment-receipt'], ['is pending', 'delayed-attachment-receipt']]) {
  test(`should show a committed text while another attachment receipt lookup ${condition}`, { timeout: 30000 }, async () => {
    await withMobileChat(async (page) => {
      await page.getByRole('button', { name: /Bob/ }).click();
      const name = '回执待确认.bin';
      const picker = page.waitForEvent('filechooser');
      await page.getByRole('button', { name: '添加附件' }).click();
      await (await picker).setFiles({ name, mimeType: 'application/octet-stream', buffer: Buffer.from([1, 2, 3]) });
      const staged = page.getByRole('list', { name: '待发送附件' });
      const pending = staged.getByText('附件提交结果待确认');
      const draft = page.getByRole('textbox', { name: '消息', exact: true });
      await draft.fill('要保留的附件附言');
      await staged.getByRole('button', { name: '发送附件' }).press('Enter');
      await pending.waitFor();
      await page.waitForFunction(() => window.attachmentSendFixture.receiptLookups > 0);

      const text = '稍后提交的文本';
      await draft.fill(text);
      await draft.press('Enter');
      const history = page.getByRole('log', { name: '聊天记录' });
      await history.getByText(text, { exact: true }).waitFor({ timeout: 5_000 });
      assert.equal(await pending.count(), 1);
      assert.equal(await history.getByText(text, { exact: true }).count(), 1);
      assert.equal(await history.getByText(name, { exact: true }).count(), 0);
      if (query === 'delayed-attachment-receipt') {
        assert.equal(await page.evaluate(() => window.attachmentSendFixture.receiptLookups), 1);
      }

      await page.evaluate(() => window.attachmentSendFixture.confirm());
      await history.getByText(name, { exact: true }).waitFor();
      assert.equal(await history.getByText('要保留的附件附言', { exact: true }).count(), 1);
      await staged.waitFor({ state: 'detached' });
      const stats = await page.evaluate(() => ({ uploads: window.attachmentSendFixture.uploads.length,
        submissions: window.attachmentSendFixture.submissions.length }));
      assert.deepEqual(stats, { uploads: 1, submissions: 1 });
    }, `?send-attachments&${query}`);
  });
}

test('should re-upload an unavailable attachment without consuming the current draft, even after interruption', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: /Bob/ }).click();
    const picker = page.waitForEvent('filechooser');
    await page.getByRole('button', { name: '添加附件' }).click();
    const name = '不可用后重传.bin';
    const bytes = Buffer.from([0, 3, 8, 255]);
    await (await picker).setFiles({ name, mimeType: 'application/octet-stream', buffer: bytes });
    const staged = page.getByRole('list', { name: '待发送附件' });
    const draft = page.getByRole('textbox', { name: '消息', exact: true });
    const history = page.getByRole('log', { name: '聊天记录' });
    await draft.fill('原文件附言');
    await staged.getByRole('button', { name: '发送附件' }).click();
    await staged.getByRole('alert').getByText('附件不可用，可重新上传。').waitFor();
    assert.equal(await history.getByText(name, { exact: true }).count(), 0);
    assert.equal(await page.evaluate(() => window.attachmentSendFixture.uploads.length), 1);

    const newDraft = '另写的消息'.repeat(220);
    await draft.fill(newDraft);
    await staged.getByRole('button', { name: '重新上传附件' }).press('Enter');
    await staged.getByText('附件上传中断').waitFor();
    assert.equal(await draft.inputValue(), newDraft);
    await staged.getByRole('button', { name: '重试附件' }).press('Enter');
    assert.equal(await page.getByText('附件说明最多 1024 个字符。').count(), 0);
    await history.getByText(name, { exact: true }).waitFor();
    assert.equal(await history.getByText(name, { exact: true }).count(), 1);
    assert.equal(await history.getByText('原文件附言', { exact: true }).count(), 1);
    assert.equal(await draft.inputValue(), newDraft);
    assert.equal(await staged.count(), 0);

    const { uploads, submissions } = await page.evaluate(() => window.attachmentSendFixture);
    assert.equal(uploads.length, 3);
    const [original, replacement, resumed] = uploads;
    assert.notEqual(replacement.id, original.id);
    assert.deepEqual(resumed, replacement);
    assert.deepEqual(uploads.map((upload) => upload.bytes), Array(3).fill(Array.from(bytes)));
    assert.deepEqual(submissions, [original, replacement].map(({ conversation, id }) => ({
      conversation, id, caption: '原文件附言',
    })));
  }, '?send-attachments&rejected-attachment=404');
});

test('should allow removing a forbidden attachment without offering another upload', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: /Bob/ }).click();
    const picker = page.waitForEvent('filechooser');
    await page.getByRole('button', { name: '添加附件' }).click();
    const name = '发送被拒绝.bin';
    await (await picker).setFiles({ name, mimeType: 'application/octet-stream', buffer: Buffer.from([1]) });
    const staged = page.getByRole('list', { name: '待发送附件' });
    await staged.getByRole('button', { name: '发送附件' }).click();
    await staged.getByRole('alert').getByText('服务器拒绝发送附件').waitFor();
    assert.equal(await staged.getByRole('button', { name: /重试|重新上传/ }).count(), 0);
    await staged.getByRole('button', { name: '移除附件' }).click();
    assert.equal(await staged.count(), 0);
    assert.equal(await page.evaluate(() => window.attachmentSendFixture.uploads.length), 1);
    assert.equal(await page.getByRole('log', { name: '聊天记录' }).getByText(name, { exact: true }).count(), 0);
  }, '?send-attachments&rejected-attachment=403');
});

test('should cancel a retried upload without submitting a message even if the upload resolves late', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: /Bob/ }).click();
    const picker = page.waitForEvent('filechooser');
    await page.getByRole('button', { name: '添加附件' }).click();
    await (await picker).setFiles({ name: '取消重试.bin', mimeType: 'application/octet-stream', buffer: Buffer.from('12345678') });
    const staged = page.getByRole('list', { name: '待发送附件' });
    const draft = page.getByRole('textbox', { name: '消息', exact: true });
    await draft.fill('取消后保留的附言');
    await staged.getByRole('button', { name: '发送附件' }).click();
    await staged.getByRole('button', { name: '重试附件' }).click();
    await staged.getByRole('progressbar').waitFor();
    await staged.getByRole('button', { name: '取消附件' }).press('Enter');
    await page.waitForFunction(() => window.attachmentSendFixture.cancelled === true);
    await page.evaluate(() => window.attachmentSendFixture.finishUpload());
    assert.equal(await draft.evaluate((element) => element === document.activeElement), true,
      'Cancelling a focused upload must return keyboard focus to the composer');
    await page.waitForFunction(() => window.attachmentSendFixture.lateUploadCompleted === true);
    assert.equal(await page.evaluate(() => window.attachmentSendFixture.submissions.length), 0);
    assert.equal(await staged.count(), 0);
    assert.equal(await draft.inputValue(), '取消后保留的附言');
    assert.equal(await page.getByRole('log', { name: '聊天记录' }).getByText('取消重试.bin', { exact: true }).count(), 0);
  }, '?send-attachments&interrupted-attachment');
});

test('should keep a long draft and send button visible above the mobile keyboard with many staged files', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: /Bob/ }).click();
    const picker = page.waitForEvent('filechooser');
    await page.getByRole('button', { name: '添加附件' }).click();
    await (await picker).setFiles(Array.from({ length: 12 }, (_, index) => ({
      name: `候选附件-${index + 1}.bin`, mimeType: 'application/octet-stream', buffer: Buffer.from([index + 1]),
    })));
    const input = page.getByRole('textbox', { name: '消息', exact: true });
    const queue = page.getByRole('list', { name: '待发送附件' });
    const text = '保留这段多行草稿。\n'.repeat(20);
    await input.fill(text);
    await input.evaluate((element) => element.setSelectionRange(15, 20));
    await page.getByRole('log', { name: '聊天记录' }).evaluate((element) => {
      element.scrollTop = 0;
      element.dispatchEvent(new Event('scroll'));
    });
    await page.getByRole('button', { name: '返回最新' }).waitFor();
    await page.evaluate(() => {
      let frame = { height: 340, top: 28 };
      window.setKeyboardFrame = (height, top) => {
        frame = { height, top };
        visualViewport.dispatchEvent(new Event('resize'));
      };
      Object.defineProperties(visualViewport, {
        height: { configurable: true, get: () => frame.height },
        offsetTop: { configurable: true, get: () => frame.top },
        scale: { configurable: true, get: () => 1 },
      });
      visualViewport.dispatchEvent(new Event('resize'));
    });
    await page.waitForFunction(() => document.querySelector('.chat-shell').getBoundingClientRect().height === 340);
    const visible = await page.evaluate(() => {
      const shell = document.querySelector('.chat-shell').getBoundingClientRect();
      return ['#message-draft', '.send-button', '.composer-attach', '.composer-attachments'].map((selector) => {
        const box = document.querySelector(selector).getBoundingClientRect();
        return box.top >= shell.top && box.bottom <= shell.bottom && box.height > 0;
      });
    });
    assert.deepEqual(visible, [true, true, true, true], 'The keyboard must leave the draft, send button and scrollable attachment queue on screen');
    assert.equal(await queue.getByRole('listitem').count(), 12);
    assert.equal(await queue.evaluate((element) => {
      element.scrollTop = element.scrollHeight;
      return element.scrollTop > 0;
    }), true);
    assert.deepEqual(await input.evaluate((element) => [element.selectionStart, element.selectionEnd, document.activeElement === element]), [15, 20, true]);

    await page.evaluate(() => window.setKeyboardFrame(844, 0));
    await page.waitForFunction(() => document.querySelector('.chat-shell').getBoundingClientRect().height === 844);
    assert.equal(await input.inputValue(), text);
    assert.equal(await queue.getByRole('listitem').count(), 12);
  }, '?send-attachments');
});

test('should keep the latest message in view as the composer grows while preserving a deliberate reading position', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: /Bob/ }).click();
    const timeline = page.getByRole('log', { name: '聊天记录' });
    const draft = page.getByRole('textbox', { name: '消息', exact: true });
    await draft.fill('带附件的未发送草稿');
    await page.evaluate(() => {
      let height = 420;
      window.changeKeyboardHeight = (value) => {
        height = value;
        visualViewport.dispatchEvent(new Event('resize'));
      };
      Object.defineProperties(visualViewport, {
        height: { configurable: true, get: () => height },
        offsetTop: { configurable: true, get: () => 0 },
        scale: { configurable: true, get: () => 1 },
      });
      visualViewport.dispatchEvent(new Event('resize'));
    });
    await page.waitForFunction(() => document.querySelector('.chat-shell').getBoundingClientRect().height === 420);
    const position = () => timeline.evaluate((log) => {
      const top = log.getBoundingClientRect().top;
      const row = [...log.querySelectorAll('[data-message-sequence]')].find((message) => message.getBoundingClientRect().bottom > top);
      return { height: log.clientHeight, bottomGap: log.scrollHeight - log.clientHeight - log.scrollTop,
        sequence: row?.dataset.messageSequence, offset: row?.getBoundingClientRect().top - top };
    });
    const waitForPaint = () => page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))));
    const before = await position();
    assert.ok(before.bottomGap <= 2);
    const add = () => draft.evaluate((element) => {
      const clipboardData = new DataTransfer();
      for (const name of ['第一个.bin', '第二个.bin']) clipboardData.items.add(new File(['x'], name, { type: 'application/octet-stream' }));
      element.dispatchEvent(new ClipboardEvent('paste', { bubbles: true, cancelable: true, clipboardData }));
    });
    await add();
    const staged = page.getByRole('list', { name: '待发送附件' });
    await staged.getByText('第二个.bin', { exact: true }).waitFor();
    await waitForPaint();
    const after = await position();
    assert.ok(after.height < before.height - 20, JSON.stringify({ before, after }));
    assert.ok(after.bottomGap <= 2, `Latest history moved ${after.bottomGap}px below the viewport`);

    await timeline.evaluate((log) => {
      log.scrollTop = log.scrollHeight - log.clientHeight - 720;
      log.dispatchEvent(new Event('scroll'));
    });
    await page.getByRole('button', { name: '返回最新' }).waitFor();
    const reading = await position();
    const remove = staged.getByRole('button', { name: '移除附件' });
    await remove.first().press('Enter');
    await remove.first().press('Enter');
    await staged.waitFor({ state: 'detached' });
    await page.evaluate(() => window.changeKeyboardHeight(844));
    await page.waitForFunction(() => document.querySelector('.chat-shell').getBoundingClientRect().height === 844);
    await waitForPaint();
    const restored = await position();
    assert.equal(restored.sequence, reading.sequence);
    assert.ok(Math.abs(restored.offset - reading.offset) <= 2, JSON.stringify({ reading, restored }));
    assert.equal(await draft.inputValue(), '带附件的未发送草稿');
    assert.equal(await draft.evaluate((element) => element === document.activeElement), true);
  }, '?send-attachments');
});

test('should accept a file dropped onto the conversation history and preserve the draft', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: /Bob/ }).click();
    const history = page.getByRole('log', { name: '聊天记录' });
    const draft = page.getByRole('textbox', { name: '消息', exact: true });
    await draft.fill('给历史区拖入的文件加说明');
    const dispatch = (type, files = true) => history.evaluate((element, { type, files }) => {
      const transfer = new DataTransfer();
      if (files) transfer.items.add(new File(['history drop'], '历史区拖入.txt', { type: 'text/plain' }));
      else transfer.setData('text/plain', '拖动的是普通文本');
      const relatedTarget = type === 'dragleave' ? document.body : null;
      return !element.dispatchEvent(new DragEvent(type, { bubbles: true, cancelable: true, dataTransfer: transfer, relatedTarget }));
    }, { type, files });
    const hint = page.getByRole('status').filter({ hasText: '松开放入文件' });
    assert.equal(await dispatch('dragover', false), false, 'Plain text keeps native drag handling');
    assert.equal(await hint.count(), 0);
    assert.equal(await dispatch('dragover'), true, 'The history area must accept file drags');
    await hint.waitFor();
    await dispatch('dragleave');
    await hint.waitFor({ state: 'hidden' });
    assert.equal(await dispatch('dragover'), true);
    assert.equal(await dispatch('drop'), true);
    await hint.waitFor({ state: 'hidden' });
    const staged = page.getByRole('list', { name: '待发送附件' });
    await staged.getByText('历史区拖入.txt', { exact: true }).waitFor();
    assert.equal(await staged.getByRole('listitem').count(), 1);
    assert.equal(await history.getByText('历史区拖入.txt', { exact: true }).count(), 0);
    assert.equal(await draft.inputValue(), '给历史区拖入的文件加说明');
    await staged.getByRole('button', { name: '发送附件' }).click();
    await history.getByText('历史区拖入.txt', { exact: true }).waitFor();
    await history.getByText('给历史区拖入的文件加说明', { exact: true }).waitFor();
  }, '?send-attachments');
});

test('should release a group image preview when the file gateway denies another read', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: /成员验收群/ }).click();
    const card = page.getByRole('group', { name: '图片附件' });
    const preview = card.getByRole('button', { name: '预览' });
    await preview.press('Enter');
    const dialog = page.getByRole('dialog', { name: '样图.png' });
    const picture = dialog.getByRole('img', { name: '样图.png' });
    await picture.waitFor();
    const url = await picture.getAttribute('src');
    assert.ok(url?.startsWith('blob:'));
    await page.evaluate(() => window.groupAttachmentFixture.setDenied(true));
    await dialog.getByRole('button', { name: '下载原文件' }).press('Enter');
    await dialog.waitFor({ state: 'detached' });
    await card.getByText('此附件当前不可读取。').waitFor();
    assert.equal(await preview.evaluate((button) => document.activeElement === button), true);
    assert.equal(await page.evaluate((value) => fetch(value).then(() => true, () => false), url), false);
    assert.equal(await page.getByRole('heading', { name: '成员验收群' }).isVisible(), true);

    await page.evaluate(() => window.groupAttachmentFixture.setDenied(false));
    await preview.press('Enter');
    await picture.waitFor();
    const restored = await picture.getAttribute('src');
    assert.ok(restored?.startsWith('blob:') && restored !== url);
    await page.evaluate(() => window.rosterFixture.revoke());
    await dialog.waitFor({ state: 'detached' });
    await card.waitFor({ state: 'detached' });
    assert.equal(await page.evaluate((value) => fetch(value).then(() => true, () => false), restored), false);
  }, '?attachments&group-roster&group-file-revoke');
});

test('should close an attachment preview and ignore the original download when the reader is withdrawn', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    const card = page.getByRole('group', { name: '图片附件' });
    const preview = card.getByRole('button', { name: '预览' });
    const dialog = page.getByRole('dialog', { name: '样图.png' });
    const image = dialog.getByRole('img', { name: '样图.png' });
    const downloads = [];
    page.on('download', (download) => downloads.push(download.suggestedFilename()));
    await preview.press('Enter');
    await image.evaluate((element) => element.decode());
    const previous = await image.getAttribute('src');
    assert.ok(previous?.startsWith('blob:'));
    await page.evaluate(() => window.attachmentAuthorityFixture.delay());
    await dialog.getByRole('button', { name: '下载原文件' }).press('Enter');
    await page.waitForFunction(() => !!window.attachmentReadFixture);
    await page.evaluate(() => window.attachmentAuthorityFixture.withdraw());
    await dialog.waitFor({ state: 'detached' });
    await card.getByText('当前版本暂不支持读取附件。').waitFor();
    assert.equal(await card.evaluate((element) => document.activeElement === element), true);
    assert.equal(await page.evaluate(() => window.attachmentReadFixture.cancelled), true);
    assert.equal(await page.evaluate((value) => fetch(value).then(() => true, () => false), previous), false);

    await page.evaluate(() => {
      window.attachmentReadFixture.finish();
      window.attachmentAuthorityFixture.restore();
    });
    await preview.press('Enter');
    await image.evaluate((element) => element.decode());
    assert.notEqual(await image.getAttribute('src'), previous);
    assert.deepEqual(downloads, []);
  }, '?attachments&attachment-authority');
});

test('should return focus to the exact attachment action after cancelling a pending card read', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    const card = page.getByRole('group', { name: '图片附件' });
    const preview = card.getByRole('button', { name: '预览', exact: true });
    const download = card.getByRole('button', { name: '下载', exact: true });
    const cancel = card.getByRole('button', { name: '取消读取', exact: true });
    const dialog = page.getByRole('dialog', { name: '样图.png' });
    const downloads = [];
    page.on('download', (event) => downloads.push(event.suggestedFilename()));

    await card.waitFor();
    for (const action of [preview, download]) {
      await page.evaluate(() => window.attachmentAuthorityFixture.delay());
      await action.press('Enter');
      await page.waitForFunction(() => window.attachmentReadFixture && !window.attachmentReadFixture.cancelled);
      await cancel.press('Enter');
      await cancel.waitFor({ state: 'detached' });
      assert.equal(await page.evaluate(() => window.attachmentReadFixture.cancelled), true);
      assert.equal(await action.evaluate((button) => button === document.activeElement), true, 'Cancel must restore the initiating control');
      await page.evaluate(() => {
        window.attachmentReadFixture.finish();
        delete window.attachmentReadFixture;
      });
    }

    assert.equal(await dialog.count(), 0);
    assert.deepEqual(downloads, []);
    await preview.press('Enter');
    await dialog.getByRole('img', { name: '样图.png' }).evaluate((image) => image.decode());
    await page.keyboard.press('Escape');
    await dialog.waitFor({ state: 'detached' });
    assert.equal(await preview.evaluate((button) => button === document.activeElement), true);
  }, '?attachments&attachment-authority');
});

test('should restore focus to the download action when its focused cancel control disappears', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    page.setDefaultTimeout(8000);
    const card = page.getByRole('group', { name: '图片附件' });
    const viewer = page.getByRole('dialog', { name: '样图.png' });
    const image = viewer.getByRole('img', { name: '样图.png' });
    await card.waitFor();
    for (const surface of [card, viewer]) {
      if (surface === viewer) {
        await card.getByRole('button', { name: '预览', exact: true }).press('Enter');
        await image.evaluate((element) => element.decode());
      }
      await page.evaluate(() => {
        delete window.attachmentReadFixture;
        window.attachmentAuthorityFixture.delay();
      });
      const download = surface.getByRole('button', { name: surface === viewer ? '下载原文件' : '下载', exact: true });
      const cancel = surface.getByRole('button', { name: '取消读取', exact: true });
      await download.press('Enter');
      await page.waitForFunction(() => !!window.attachmentReadFixture);
      await cancel.focus();
      assert.equal(await cancel.evaluate((button) => button === document.activeElement), true);

      const saved = page.waitForEvent('download');
      await page.evaluate(() => window.attachmentReadFixture.finish());
      const file = await saved;
      await cancel.waitFor({ state: 'detached' });
      assert.equal(await download.evaluate((button) => button === document.activeElement), true,
        'Completing the download must retain a focusable action after removing Cancel');
      assert.equal(file.suggestedFilename(), '样图.png');
      assert.deepEqual(await readFile(await file.path()), Buffer.from(await page.evaluate(() => window.photoAttachmentBytes)));
    }
    assert.equal(await image.isVisible(), true, 'Downloading the original must keep the viewer available');
    await page.keyboard.press('Escape');
    await viewer.waitFor({ state: 'detached' });
  }, '?attachments&attachment-authority');
});

test('should preserve the keyboard cancel action if the preview fails during an original download', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    const card = page.getByRole('group', { name: '图片附件' });
    const opener = card.getByRole('button', { name: '预览', exact: true });
    const viewer = page.getByRole('dialog', { name: '样图.png' });
    const image = viewer.getByRole('img', { name: '样图.png' });
    const download = viewer.getByRole('button', { name: '下载原文件' });
    const cancel = viewer.getByRole('button', { name: '取消读取' });
    const downloads = [];
    page.on('download', (file) => downloads.push(file.suggestedFilename()));

    await opener.press('Enter');
    await image.evaluate((element) => element.decode());
    const previewUrl = await image.getAttribute('src');
    await page.evaluate(() => window.attachmentAuthorityFixture.delay());
    await download.press('Enter');
    await page.waitForFunction(() => Boolean(window.attachmentReadFixture));
    await cancel.focus();

    // Make the browser decoder fail while the separate authorized download is pending.
    await image.evaluate((element) => {
      const corrupt = URL.createObjectURL(new Blob(['invalid PNG'], { type: 'image/png' }));
      element.addEventListener('error', () => URL.revokeObjectURL(corrupt), { once: true });
      element.src = corrupt;
    });
    await viewer.getByRole('alert').getByText('无法预览此附件。').waitFor();
    assert.equal(await cancel.evaluate((button) => document.activeElement === button), true,
      'a preview decoding error must leave the pending download cancellable by keyboard');
    assert.equal(await page.evaluate((url) => fetch(url).then(() => true, () => false), previewUrl), false);

    await page.keyboard.press('Enter');
    await cancel.waitFor({ state: 'detached' });
    assert.equal(await download.evaluate((button) => document.activeElement === button), true);
    assert.equal(await page.evaluate(() => {
      window.attachmentReadFixture.finish();
      return window.attachmentReadFixture.cancelled;
    }), true);

    const saved = page.waitForEvent('download');
    await page.keyboard.press('Enter');
    const file = await saved;
    assert.deepEqual(downloads, ['样图.png']);
    assert.deepEqual(await readFile(await file.path()), Buffer.from(await page.evaluate(() => window.photoAttachmentBytes)));
    await page.keyboard.press('Escape');
    await viewer.waitFor({ state: 'detached' });
    assert.equal(await opener.evaluate((button) => document.activeElement === button), true);
  }, '?attachments&attachment-authority');
});

test('should keep keyboard focus in a narrow image preview and restore it to the opener on Escape', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: /Bob/ }).click();
    const chat = page.getByRole('main', { name: '消息会话' });
    const draft = chat.getByRole('textbox', { name: '消息', exact: true });
    await draft.fill('预览前的草稿');
    const opener = page.getByRole('group', { name: '图片附件' }).getByRole('button', { name: '预览' });
    await opener.focus();
    await page.keyboard.press('Enter');
    await page.getByRole('img', { name: '样图.png' }).waitFor();
    const viewer = page.getByRole('dialog', { name: '样图.png' });
    assert.equal(await viewer.count(), 1, 'The decoded picture should be presented in a named modal');
    const close = viewer.getByRole('button', { name: '关闭预览' });
    const download = viewer.getByRole('button', { name: '下载原文件' });
    assert.equal(await close.evaluate((element) => element === document.activeElement), true);
    await page.keyboard.press('Tab');
    assert.equal(await download.evaluate((element) => element === document.activeElement), true);
    await page.keyboard.press('Shift+Tab');
    assert.equal(await close.evaluate((element) => element === document.activeElement), true);
    await page.keyboard.press('Shift+Tab');
    assert.equal(await download.evaluate((element) => element === document.activeElement), true);
    const downloadEvent = page.waitForEvent('download');
    await page.keyboard.press('Enter');
    const result = await downloadEvent;
    assert.equal(result.suggestedFilename(), '样图.png');
    assert.deepEqual(await readFile(await result.path()), Buffer.from(await page.evaluate(() => window.photoAttachmentBytes)));
    assert.equal(await viewer.getByRole('img', { name: '样图.png' }).isVisible(), true);
    await page.keyboard.press('Escape');
    await viewer.waitFor({ state: 'detached' });
    assert.equal(await opener.evaluate((element) => element === document.activeElement), true);
    assert.equal(await chat.isVisible(), true);
    assert.equal(await draft.inputValue(), '预览前的草稿');
  }, '?attachments');
});

test('should show the selected contact profile and restore keyboard focus and draft on close', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: /Bob/ }).click();
    const chat = page.getByRole('main', { name: '消息会话' });
    const draft = chat.getByRole('textbox', { name: '消息', exact: true });
    await draft.fill('查看资料前的草稿');
    const opener = chat.getByRole('button', { name: '联系人资料' });
    assert.equal(await opener.count(), 1, 'A private chat should offer its contact profile in the header');
    await opener.focus();
    await page.keyboard.press('Enter');
    const dialog = page.getByRole('dialog', { name: '联系人资料' });
    await dialog.getByText('bob0000000000042', { exact: true }).waitFor();
    assert.equal(await dialog.getByText('Bob', { exact: true }).count(), 1);
    assert.equal(await dialog.getByText('42', { exact: true }).count(), 0);
    const close = dialog.getByRole('button', { name: '关闭' });
    assert.equal(await close.evaluate((element) => element === document.activeElement), true);
    await page.keyboard.press('Escape');
    await dialog.waitFor({ state: 'detached' });
    assert.equal(await opener.evaluate((element) => element === document.activeElement), true);
    assert.equal(await draft.inputValue(), '查看资料前的草稿');
  });
});

test('should keep the verified contact nickname in the sidebar after an older profile read arrives', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: /Bob/ }).click();
    await page.clock.install();
    const draft = page.getByRole('textbox', { name: '消息', exact: true });
    await draft.fill('昵称更新以前的草稿');
    const opener = page.getByRole('button', { name: '联系人资料', exact: true });
    await opener.click();
    const profile = page.getByRole('dialog', { name: '联系人资料' });
    await profile.getByText('Bob', { exact: true }).waitFor();
    await page.evaluate(() => window.contactPresenceFixture.holdNextRead());
    await page.clock.fastForward(30_100);
    await page.waitForFunction(() => window.contactPresenceFixture.readWaiting);
    await page.evaluate(() => {
      window.contactPresenceFixture.visibility(false);
      window.contactPresenceFixture.rename('新昵称小波');
      window.contactPresenceFixture.visibility(true);
    });
    await profile.getByText('新昵称小波', { exact: true }).waitFor();
    await page.evaluate(async () => {
      window.contactPresenceFixture.releaseRead();
      await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    });
    assert.equal(await profile.getByText('Bob', { exact: true }).count(), 0);
    await profile.getByRole('button', { name: '关闭', exact: true }).click();
    assert.equal(await opener.evaluate((element) => element === document.activeElement), true);
    await page.getByRole('button', { name: '返回会话列表' }).click();
    const search = page.getByRole('searchbox', { name: '搜索会话' });
    await search.fill('新昵称小波');
    const result = page.getByRole('navigation', { name: '会话列表' }).getByRole('button', { name: /新昵称小波/ });
    await result.click();
    assert.equal(await draft.inputValue(), '昵称更新以前的草稿');
  }, '?contact-presence');
});

test('should distinguish confirmed offline presence from expiry and local disconnection', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: /Bob/ }).click();
    await page.clock.install();
    await page.evaluate(() => window.contactPresenceFixture.set({ state: 'online', expiresAt: Date.now() + 1800 }));
    await page.getByRole('button', { name: '联系人资料', exact: true }).click();
    const dialog = page.getByRole('dialog', { name: '联系人资料' });
    const online = dialog.getByText('在线', { exact: true });
    const offline = dialog.getByText('离线', { exact: true });
    await online.waitFor({ timeout: 5000 });
    await page.evaluate(() => window.contactPresenceFixture.set(undefined));
    await page.clock.fastForward(2_000);
    await online.waitFor({ state: 'hidden' });
    assert.equal(await offline.count(), 0, 'An expired positive observation must remain unknown');
    assert.equal(await dialog.getByText('Bob', { exact: true }).isVisible(), true);

    await page.evaluate(() => window.contactPresenceFixture.set({ state: 'offline' }));
    await page.clock.fastForward(31_000);
    await offline.waitFor({ timeout: 5_000 });

    await page.evaluate(() => window.chatAccessibilityFixture.connect(false));
    await page.getByRole('status', { name: '连接状态' }).getByText('消息连接正在重连。', { exact: true }).waitFor();
    await page.evaluate(() => {
      window.contactPresenceFixture.set({ state: 'offline' });
      window.chatAccessibilityFixture.connect(true);
    });
    await offline.waitFor();
    await page.evaluate(() => window.chatAccessibilityFixture.connect(false));
    await offline.waitFor({ state: 'hidden' });
    assert.equal(await dialog.getByText('Bob', { exact: true }).isVisible(), true);
  }, '?chat-accessibility&contact-presence');
});

test('should recheck contact presence on return and ignore a read from the previous visible session', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: /Bob/ }).click();
    await page.clock.install();
    await page.evaluate(() => window.contactPresenceFixture.set({ state: 'online', expiresAt: Date.now() + 60_000 }));
    const draft = page.getByRole('textbox', { name: '消息', exact: true });
    await draft.fill('恢复联系人状态时保留草稿');
    const opener = page.getByRole('button', { name: '联系人资料', exact: true });
    await opener.click();
    const dialog = page.getByRole('dialog', { name: '联系人资料' });
    const online = dialog.getByText('在线', { exact: true });
    const offline = dialog.getByText('离线', { exact: true });
    await online.waitFor();
    await page.evaluate(() => window.contactPresenceFixture.holdNextRead());
    await page.clock.fastForward(30_100);
    await page.waitForFunction(() => window.contactPresenceFixture.readWaiting);
    await page.evaluate(() => {
      window.contactPresenceFixture.visibility(false);
      window.contactPresenceFixture.set({ state: 'offline' });
      window.contactPresenceFixture.visibility(true);
    });
    await offline.waitFor({ timeout: 3_500 });
    await page.evaluate(async () => {
      window.contactPresenceFixture.releaseRead();
      await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    });
    assert.equal(await online.count(), 0);
    assert.equal(await offline.isVisible(), true);
    const reads = await page.evaluate(() => {
      window.contactPresenceFixture.visibility(false);
      return window.contactPresenceFixture.reads;
    });
    await page.clock.fastForward(31_000);
    assert.equal(await page.evaluate(() => window.contactPresenceFixture.reads), reads);
    assert.equal(await offline.count(), 0);
    await page.evaluate(() => window.contactPresenceFixture.visibility(true));
    await offline.waitFor();
    await dialog.getByRole('button', { name: '关闭', exact: true }).click();
    assert.equal(await opener.evaluate((element) => document.activeElement === element), true);
    assert.equal(await draft.inputValue(), '恢复联系人状态时保留草稿');
  }, '?contact-presence');
});

test('should manage another device from a narrow keyboard-accessible account dialog', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    const revision = '2026-12-04T08:00:00.123456Z';
    const current = { deviceKeyRef: 'mp_dk_00000000000000000000000001', isCurrent: true, revision };
    const other = { deviceKeyRef: 'mp_dk_00000000000000000000000002', isCurrent: false, revision, platform: 'web' };
    const calls = [];
    await page.route('**/api/im-auth/sessions/devices', (route) => route.fulfill({ json: { devices: calls.length ? [current] : [current, other] } }));
    await page.route('**/api/im-auth/sessions/remove-device', (route) => {
      calls.push(route.request().postDataJSON());
      return route.fulfill({ json: {} });
    });
    const open = page.getByRole('button', { name: '账号与设备' });
    await open.focus();
    await page.keyboard.press('Enter');
    const dialog = page.getByRole('dialog', { name: '账号与设备' });
    const exit = dialog.getByRole('button', { name: '退出 浏览器 000002' });
    await exit.focus();
    await page.keyboard.press('Enter');
    assert.equal(calls.length, 0);
    await dialog.getByRole('button', { name: '取消', exact: true }).click();
    assert.equal(await exit.evaluate((element) => element === document.activeElement), true);
    await page.keyboard.press('Enter');
    await dialog.getByRole('button', { name: '确认退出设备' }).focus();
    await page.keyboard.press('Enter');
    await dialog.getByText('没有其他设备', { exact: true }).waitFor();
    assert.deepEqual(calls, [{ deviceSession: 'mpdv_fixture', deviceKeyRef: other.deviceKeyRef, revision }]);
    assert.equal(await dialog.getByText('授权有效', { exact: true }).isVisible(), true);
    await page.keyboard.press('Escape');
    await dialog.waitFor({ state: 'detached' });
    assert.equal(await open.evaluate((element) => element === document.activeElement), true);
  }, '?manage-devices');
});

test('should reconcile an uncertain remote logout after the device listing recovers', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    page.setDefaultTimeout(8000);
    const revision = '2026-12-04T08:00:00.123456Z';
    const current = { deviceKeyRef: 'mp_dk_00000000000000000000000001', isCurrent: true, revision };
    const target = { deviceKeyRef: 'mp_dk_00000000000000000000000002', isCurrent: false, revision, platform: 'web' };
    const third = { deviceKeyRef: 'mp_dk_00000000000000000000000003', isCurrent: false, revision, platform: 'desktop' };
    let listCalls = 0;
    const submissions = [];
    await page.route('**/api/im-auth/sessions/devices', (route) => {
      listCalls++;
      if (listCalls === 2) return route.fulfill({ status: 503, json: { error: 'temporary list error' } });
      return route.fulfill({ json: { devices: listCalls === 1 ? [current, target, third] : [current, third] } });
    });
    await page.route('**/api/im-auth/sessions/remove-device', (route) => {
      submissions.push(route.request().postDataJSON());
      return route.abort('failed');
    });

    await page.getByRole('button', { name: '账号与设备', exact: true }).press('Enter');
    const dialog = page.getByRole('dialog', { name: '账号与设备' });
    const targetAction = dialog.getByRole('button', { name: '退出 浏览器 000002', exact: true });
    const thirdAction = dialog.getByRole('button', { name: '退出 桌面客户端 000003', exact: true });
    await targetAction.press('Enter');
    await dialog.getByRole('button', { name: '确认退出设备', exact: true }).press('Enter');
    await dialog.getByRole('alert').getByText('暂时无法读取其他设备，无法核对退出结果。', { exact: true }).waitFor();
    await dialog.getByRole('button', { name: '刷新设备', exact: true }).press('Enter');
    await thirdAction.waitFor();
    assert.equal(await targetAction.count(), 0);
    assert.equal(await dialog.getByRole('status').getByText('所选设备已不在当前列表中。', { exact: true }).count(), 1,
      'A recovered list that omits the target must resolve its uncertain status');
    assert.equal(await dialog.getByText('授权有效', { exact: true }).isVisible(), true);
    assert.equal(listCalls, 3);
    assert.deepEqual(submissions, [{ deviceSession: 'mpdv_fixture', deviceKeyRef: target.deviceKeyRef, revision }]);
  }, '?manage-devices');
});

test('should stop waiting on stalled remote logout and list requests without resubmitting the logout', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.clock.install();
    page.setDefaultTimeout(8000);
    const revision = '2026-12-04T08:00:00.123456Z';
    const current = { deviceKeyRef: 'mp_dk_00000000000000000000000001', isCurrent: true, revision };
    const target = { deviceKeyRef: 'mp_dk_00000000000000000000000002', isCurrent: false, revision, platform: 'web' };
    const hold = Promise.withResolvers();
    const submitted = Promise.withResolvers();
    const lookupStarted = Promise.withResolvers();
    let lists = 0;
    const writes = [];
    await page.route('**/api/im-auth/sessions/devices', async (route) => {
      lists++;
      if (lists === 2) {
        lookupStarted.resolve();
        await hold.promise;
        await route.abort('failed').catch(() => {});
        return;
      }
      await route.fulfill({ json: { devices: lists === 1 ? [current, target] : [current] } });
    });
    await page.route('**/api/im-auth/sessions/remove-device', async (route) => {
      writes.push(route.request().postDataJSON());
      submitted.resolve();
      await hold.promise;
      await route.abort('failed').catch(() => {});
    });

    try {
      await page.getByRole('button', { name: '账号与设备', exact: true }).press('Enter');
      const dialog = page.getByRole('dialog', { name: '账号与设备' });
      await dialog.getByRole('button', { name: '退出 浏览器 000002', exact: true }).press('Enter');
      await dialog.getByRole('button', { name: '确认退出设备', exact: true }).press('Enter');
      await submitted.promise;
      await page.clock.fastForward(10_050);
      await dialog.getByText('正在核对设备退出结果…', { exact: true }).waitFor({ timeout: 2000 });
      await lookupStarted.promise;
      await page.clock.fastForward(10_050);
      await dialog.getByRole('alert').getByText('暂时无法读取其他设备，无法核对退出结果。', { exact: true }).waitFor();
      await dialog.getByRole('button', { name: '刷新设备', exact: true }).press('Enter');
      await dialog.getByRole('status').getByText('所选设备已不在当前列表中。', { exact: true }).waitFor();
      assert.equal(lists, 3);
      assert.deepEqual(writes, [{ deviceSession: 'mpdv_fixture', deviceKeyRef: target.deviceKeyRef, revision }]);
    } finally { hold.resolve(); }
  }, '?manage-devices');
});

test('should retain the pending remote logout across current-device authorization rechecks', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    page.setDefaultTimeout(8000);
    const revision = '2026-12-04T08:00:00.123456Z';
    const current = { deviceKeyRef: 'mp_dk_00000000000000000000000001', isCurrent: true, revision };
    const target = { deviceKeyRef: 'mp_dk_00000000000000000000000002', isCurrent: false, revision, platform: 'web' };
    const submitted = Promise.withResolvers();
    const release = Promise.withResolvers();
    const interrupted = Promise.withResolvers();
    let listings = 0;
    let committed = false;
    const requests = [];
    await page.route('**/api/im-auth/sessions/devices', (route) => {
      listings++;
      return route.fulfill({ json: { devices: committed ? [current] : [current, target] } });
    });
    await page.route('**/api/im-auth/sessions/remove-device', async (route) => {
      requests.push(route.request().postDataJSON());
      submitted.resolve();
      await release.promise;
      committed = true;
      await route.abort('failed');
      interrupted.resolve();
    });

    await page.getByRole('button', { name: '账号与设备', exact: true }).press('Enter');
    const dialog = page.getByRole('dialog', { name: '账号与设备' });
    const recheck = dialog.getByRole('button', { name: '重新核验', exact: true });
    const section = dialog.getByRole('region', { name: '其他设备' });
    const logout = dialog.getByRole('button', { name: '退出 浏览器 000002', exact: true });
    await logout.press('Enter');
    await dialog.getByRole('button', { name: '确认退出设备', exact: true }).press('Enter');
    await submitted.promise;
    try {
      await page.evaluate(() => {
        window.readCurrentDeviceFixture = () => new Promise((resolve) => { window.finishDeviceRecheck = resolve; });
      });
      await recheck.press('Enter');
      await page.waitForFunction(() => typeof window.finishDeviceRecheck === 'function');
      await section.waitFor({ state: 'hidden' });
      await page.evaluate(() => {
        window.finishDeviceRecheck({ expiresAt: '2099-01-01T00:00:00Z' });
        delete window.readCurrentDeviceFixture;
      });
      await dialog.getByText('授权有效', { exact: true }).waitFor();
      await logout.waitFor();
      assert.equal(await logout.isDisabled(), true, 'Rechecking the current device must not enable another pending device logout');

      await page.evaluate(() => {
        window.readCurrentDeviceFixture = () => new Promise((_, reject) => { window.failDeviceRecheck = reject; });
      });
      await recheck.press('Enter');
      await page.waitForFunction(() => typeof window.failDeviceRecheck === 'function');
      await section.waitFor({ state: 'hidden' });
      const listsWhileHidden = listings;
      release.resolve();
      await interrupted.promise;
      await page.evaluate(() => {
        window.failDeviceRecheck(new Error('Temporary Auth unavailability'));
        delete window.readCurrentDeviceFixture;
      });
      await dialog.getByText('暂时无法核验此设备，请重试。', { exact: true }).waitFor();
      assert.equal(await section.isVisible(), false);
      assert.equal(listings, listsWhileHidden, 'The list must stay suspended until current-device authorization is verified again');
      await recheck.press('Enter');
      await section.getByRole('status').getByText('所选设备已不在当前列表中。', { exact: true }).waitFor();
      assert.equal(await logout.count(), 0);
      assert.deepEqual(requests, [{ deviceSession: 'mpdv_fixture', deviceKeyRef: target.deviceKeyRef, revision }]);

      await page.evaluate(() => { window.readCurrentDeviceFixture = async () => null; });
      await recheck.press('Enter');
      await dialog.getByText('此设备的授权已失效。', { exact: true }).waitFor();
      assert.equal(await dialog.locator('.managed-devices').count(), 0);
    } finally { release.resolve(); }
  }, '?manage-devices');
});

test('should keep one remote logout when the account dialog closes and reopens while it is pending', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    page.setDefaultTimeout(8000);
    const revision = '2026-12-04T08:00:00.123456Z';
    const current = { deviceKeyRef: 'mp_dk_00000000000000000000000001', isCurrent: true, revision };
    const target = { deviceKeyRef: 'mp_dk_00000000000000000000000002', isCurrent: false, revision, platform: 'web' };
    const started = Promise.withResolvers();
    const release = Promise.withResolvers();
    const done = Promise.withResolvers();
    const writes = [];
    let removed = false;
    let listingCount = 0;
    await page.route('**/api/im-auth/sessions/devices', (route) => {
      listingCount++;
      return route.fulfill({ json: { devices: removed ? [current] : [current, target] } });
    });
    await page.route('**/api/im-auth/sessions/remove-device', async (route) => {
      writes.push(route.request().postDataJSON());
      started.resolve();
      await release.promise;
      removed = true;
      await route.abort('failed');
      done.resolve();
    });
    await page.evaluate(() => {
      window.deviceRecheckCount = 0;
      window.readCurrentDeviceFixture = async () => {
        window.deviceRecheckCount++;
        return { expiresAt: '2099-01-01T00:00:00Z' };
      };
    });
    assert.equal(listingCount, 0);

    const open = page.getByRole('button', { name: '账号与设备', exact: true });
    const dialog = page.getByRole('dialog', { name: '账号与设备' });
    const targetButton = dialog.getByRole('button', { name: '退出 浏览器 000002', exact: true });
    await open.press('Enter');
    await targetButton.press('Enter');
    await dialog.getByRole('button', { name: '确认退出设备', exact: true }).press('Enter');
    await started.promise;
    try {
      await page.keyboard.press('Escape');
      await dialog.waitFor({ state: 'hidden' });
      assert.equal(await open.evaluate((button) => button === document.activeElement), true);
      await page.evaluate(() => {
        const read = window.readCurrentDeviceFixture;
        window.readCurrentDeviceFixture = async () => {
          const verified = await read();
          window.readCurrentDeviceFixture = read;
          await new Promise((resolve) => { window.finishDeviceReopen = resolve; });
          return verified;
        };
      });
      const listsBeforeAuthorization = listingCount;
      await open.press('Enter');
      await page.waitForFunction(() => typeof window.finishDeviceReopen === 'function');
      assert.equal(listingCount, listsBeforeAuthorization, 'Reopening must verify current authorization before reading the device list');
      assert.equal(await targetButton.count(), 0);
      await page.evaluate(() => window.finishDeviceReopen());
      await targetButton.waitFor();
      assert.equal(await targetButton.isDisabled(), true, 'Reopening the dialog must not enable a duplicate logout');

      await dialog.getByRole('button', { name: '关闭', exact: true }).press('Enter');
      await dialog.waitFor({ state: 'hidden' });
      const listsBeforeSettlement = listingCount;
      release.resolve();
      await done.promise;
      assert.equal(listingCount, listsBeforeSettlement, 'A closed dialog must not refresh the device list');

      await open.press('Enter');
      await dialog.getByRole('status').getByText('所选设备已不在当前列表中。', { exact: true }).waitFor();
      assert.equal(await targetButton.count(), 0);
      assert.equal(await page.evaluate(() => window.deviceRecheckCount), 3);
      assert.deepEqual(writes, [{ deviceSession: 'mpdv_fixture', deviceKeyRef: target.deviceKeyRef, revision }]);
    } finally { release.resolve(); }
  }, '?manage-devices');
});

test('should abort a pending media preview when returning to the narrow conversation list', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    const bob = page.getByRole('button', { name: /Bob/ });
    await bob.click();
    const opener = page.getByRole('group', { name: '图片附件' }).getByRole('button', { name: '预览' });
    await opener.click();
    await page.waitForFunction(() => !!window.attachmentReadFixture);
    await page.getByRole('button', { name: '返回会话列表' }).click();
    await bob.waitFor();
    assert.equal(await page.evaluate(() => window.attachmentReadFixture.cancelled), true,
      'The hidden conversation must release its pending attachment read');
    await page.evaluate(() => window.attachmentReadFixture.finish());
    await bob.click();
    await opener.waitFor();
    assert.equal(await page.getByRole('dialog', { name: '样图.png' }).count(), 0);
  }, '?attachments&delayed-preview');
});

test('should identify each attachment in keyboard actions and in the persistent read announcement', { timeout: 30000 }, async (t) => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: /Bob/ }).waitFor();
    const names = ['现场照片.png', '确认扫描件.png'];
    await page.evaluate((filenames) => {
      const canvas = document.createElement('canvas');
      canvas.width = canvas.height = 16;
      canvas.getContext('2d').fillRect(0, 0, 16, 16);
      const bytes = canvas.toDataURL('image/png').split(',')[1];
      window.seedPlaybackAttachments(filenames.map((filename) => ({ kind: 'photo', filename, mime_type: 'image/png', bytes })));
    }, names);
    await page.getByRole('button', { name: /Bob/ }).click();

    const browser = page.context().browser().browserType().name();
    const devtools = browser === 'chromium' ? await page.context().newCDPSession(page) : null;
    const [first, second] = names.map((file) => page.getByRole('group', { name: '图片附件' })
      .filter({ has: page.getByText(file, { exact: true }) }));

    /** Checks the relationship to the file shown in this card after moving keyboard focus. */
    async function expectAttachmentDescription(button, filename) {
      const description = await button.evaluate((element) => ({
        focused: element === document.activeElement,
        filename: element.ariaDescribedByElements?.map((label) => label.textContent).join(' '),
      }));
      assert.deepEqual(description, { focused: true, filename });
      if (devtools) assert.equal(await focusedAccessibilityDescription(devtools), filename);
    }

    const firstPreview = first.getByRole('button', { name: '预览', exact: true });
    await firstPreview.focus();
    await expectAttachmentDescription(firstPreview, names[0]);
    await page.keyboard.press(browser === 'webkit' && process.platform === 'darwin' ? 'Alt+Tab' : 'Tab');
    await expectAttachmentDescription(first.getByRole('button', { name: '下载', exact: true }), names[0]);

    const secondPreview = second.getByRole('button', { name: '预览', exact: true });
    const status = second.getByRole('status');
    const originalStatus = await status.elementHandle();
    assert.equal(await status.textContent(), '');
    await secondPreview.focus();
    await expectAttachmentDescription(secondPreview, names[1]);
    await page.keyboard.press('Enter');
    await status.getByText('正在读取附件', { exact: true }).waitFor();
    assert.match(await status.ariaSnapshot(), /确认扫描件\.png。/);
    assert.equal(await status.evaluate((element, original) => element === original, originalStatus), true);
    assert.equal(await first.getByRole('status').textContent(), '');
    const cancel = second.getByRole('button', { name: '取消读取', exact: true });
    await cancel.focus();
    await expectAttachmentDescription(cancel, names[1]);
    await page.keyboard.press('Enter');
    await status.getByText('正在读取附件', { exact: true }).waitFor({ state: 'detached' });
    assert.equal(await status.textContent(), '');
    assert.equal(await page.evaluate(() => {
      window.attachmentReadFixture.finish();
      return window.attachmentReadFixture.cancelled;
    }), true);
    await expectAttachmentDescription(secondPreview, names[1]);

    await page.keyboard.press('Enter');
    const dialog = page.getByRole('dialog', { name: names[1] });
    await dialog.getByRole('img', { name: names[1] }).evaluate((image) => image.decode());
    const download = dialog.getByRole('button', { name: '下载原文件' });
    await download.focus();
    await expectAttachmentDescription(download, names[1]);
    await page.keyboard.press('Escape');
    await dialog.waitFor({ state: 'detached' });
    await expectAttachmentDescription(secondPreview, names[1]);
    t.diagnostic(JSON.stringify({ browser, multipleFiles: true, filenameInReadStatus: true, browserAccessibilityTree: Boolean(devtools) }));
  }, '?playback-attachments&delayed-preview');
});

test('should cancel a delayed preview when the user resumes composing in the same chat', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: /Bob/ }).click();
    const draft = page.getByRole('textbox', { name: '消息', exact: true });
    const card = page.getByRole('group', { name: '图片附件' });
    const opener = card.getByRole('button', { name: '预览', exact: true });
    const dialog = page.getByRole('dialog', { name: '样图.png' });
    await draft.fill('等待读取时保留的草稿');
    await opener.click();
    await page.waitForFunction(() => !!window.attachmentReadFixture);
    await card.getByRole('status').getByText('正在读取附件').waitFor();
    await draft.focus();
    await page.keyboard.press('End');
    await page.keyboard.insertText('，继续输入');
    const cancelled = await page.evaluate(() => {
      window.attachmentReadFixture.finish();
      return window.attachmentReadFixture.cancelled;
    });
    await card.getByRole('status').getByText('正在读取附件').waitFor({ state: 'detached' });
    assert.equal(await card.getByRole('status').textContent(), '');
    assert.equal(await dialog.count(), 0, 'A completed preview must not interrupt typing in the composer');
    assert.equal(cancelled, true, 'The preview read should be cancelled when focus leaves its card');
    assert.equal(await draft.evaluate((input) => input === document.activeElement), true);
    assert.equal(await draft.inputValue(), '等待读取时保留的草稿，继续输入');

    await opener.press('Enter');
    await dialog.getByRole('img', { name: '样图.png' }).evaluate((image) => image.decode());
    await page.keyboard.press('Escape');
    await dialog.waitFor({ state: 'detached' });
    assert.equal(await opener.evaluate((button) => button === document.activeElement), true);
    assert.equal(await draft.inputValue(), '等待读取时保留的草稿，继续输入');
  }, '?attachments&delayed-preview');
});

test('should download the original when the user changes their mind while a preview is loading', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: /Bob/ }).click();
    const card = page.getByRole('group', { name: '图片附件' });
    const preview = card.getByRole('button', { name: '预览', exact: true });
    const download = card.getByRole('button', { name: '下载', exact: true });
    const dialog = page.getByRole('dialog', { name: '样图.png' });
    const downloads = [];
    page.on('download', (event) => downloads.push(event.suggestedFilename()));

    await preview.press('Enter');
    await page.waitForFunction(() => Boolean(window.attachmentReadFixture));

    const downloaded = new Promise((resolve) => page.once('download', resolve));
    await download.press('Enter');
    const cancelled = await page.evaluate(() => {
      window.attachmentReadFixture.finish();
      return window.attachmentReadFixture.cancelled;
    });

    assert.equal(cancelled, true, 'Downloading must cancel the superseded preview');
    const result = await downloaded;
    assert.deepEqual(downloads, ['样图.png']);
    assert.deepEqual(await readFile(await result.path()),
      Buffer.from(await page.evaluate(() => window.photoAttachmentBytes)));
    assert.equal(await dialog.count(), 0);
    assert.equal(await download.evaluate((button) => button === document.activeElement), true);
  }, '?attachments&delayed-preview');
});

/** Exercises the production viewer with browser-recorded bytes and checks each saved original. */
async function verifyNativeAttachmentPlayback(t, { webm = false } = {}) {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: /Bob/ }).waitFor();
    const engine = page.context().browser().browserType().name();
    const generator = webm && engine !== 'chromium' ? await launchTestBrowser({ engine: 'chromium' }) : undefined;
    let playable;
    try {
      const input = generator ? await generator.newPage() : page;
      if (generator) await input.goto(page.url());
      playable = (await mediaFixtures(input, { webm })).filter(({ kind }) => kind === 'audio' || kind === 'video');
      if (webm) {
        const audio = playable.find(({ kind }) => kind === 'audio');
        assert.ok(audio, 'The WebM fixture must contain an audio attachment');
        const hasTone = await input.evaluate(async (encoded) => {
          const bytes = Uint8Array.from(atob(encoded), (byte) => byte.charCodeAt(0));
          const decoder = new OfflineAudioContext(1, 1, 48_000);
          const decoded = await decoder.decodeAudioData(bytes.buffer);
          return decoded.getChannelData(0).some((sample) => Math.abs(sample) > 0.01);
        }, audio.bytes);
        assert.equal(hasTone, true, 'The recorded WebM must contain decodable audio samples');
      }
    } finally { await generator?.close(); }
    await page.evaluate((fixtures) => window.seedPlaybackAttachments(fixtures), playable);
    await page.getByRole('button', { name: /Bob/ }).click();

    /** Downloads one attachment and compares the untouched original bytes. */
    async function saveOriginal(action, filename, bytes) {
      const downloadEvent = page.waitForEvent('download');
      await action.click();
      const result = await downloadEvent;
      assert.equal(result.suggestedFilename(), filename);
      assert.deepEqual(await readFile(await result.path()), Buffer.from(bytes, 'base64'));
    }

    const played = [];
    const downloadOnly = [];
    for (const { kind, filename, bytes, mime_type: mimeType } of playable) {
      const label = kind === 'video' ? '视频附件' : '音频附件';
      const card = page.getByRole('group', { name: label });
      const preview = card.getByRole('button', { name: '预览' });
      const supported = await page.evaluate(({ kind, mimeType }) =>
        Boolean(document.createElement(kind).canPlayType(mimeType)), { kind, mimeType });
      if (webm && engine !== 'chromium' && !supported) {
        await card.getByText('此浏览器无法预览该格式。', { exact: true }).waitFor();
        assert.equal(await preview.count(), 0);
        await saveOriginal(card.getByRole('button', { name: '下载', exact: true }), filename, bytes);
        downloadOnly.push(mimeType);
        continue;
      }
      assert.equal(supported, true, `${engine} must support the ${mimeType} playback fixture`);
      await preview.click();
      const dialog = page.getByRole('dialog', { name: filename });
      const media = dialog.locator(kind);
      const url = await media.getAttribute('src');
      assert.match(url, /^blob:/);
      assert.equal(await page.evaluate((source) => fetch(source).then((response) => response.ok), url), true);
      assert.equal(await media.getAttribute('controls'), '');
      await media.evaluate(async (element) => { element.muted = true; await element.play(); });
      await page.waitForFunction((tag) => (document.querySelector('dialog[open] ' + tag)?.currentTime ?? 0) > 0, kind);
      if (kind === 'video') assert.equal(await media.evaluate((element) => element.videoWidth), 32);
      await saveOriginal(dialog.getByRole('button', { name: '下载原文件' }), filename, bytes);
      assert.equal(await media.getAttribute('src'), url);
      await dialog.getByRole('button', { name: '关闭预览' }).click();
      assert.equal(await page.evaluate((source) => fetch(source).then(() => false, () => true), url), true);
      played.push(mimeType);
    }
    if (webm) t.diagnostic(JSON.stringify({ engine, played, downloadOnly }));
  }, '?playback-attachments');
}

test('should play native audio and video in the attachment viewer and release each playback URL on close',
  { timeout: 30000 }, verifyNativeAttachmentPlayback);

test('should play recorded WebM in the viewer or download the original when decoding is unavailable',
  { timeout: 30000 }, (t) => verifyNativeAttachmentPlayback(t, { webm: true }));

test('should play authorized byte ranges in the native viewer and release each request when it closes', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: /Bob/ }).click();
    const open = page.getByRole('group', { name: '音频附件' }).getByRole('button', { name: '预览' });
    await open.click();
    const dialog = page.getByRole('dialog', { name: '长音频.wav' });
    const player = dialog.locator('audio');
    const url = await player.evaluate((element) => element.src);
    assert.match(url, /^http:\/\/127\.0\.0\.1:\d+\/im\/media\/[a-f0-9-]{36}$/);
    await player.evaluate(async (element) => { element.muted = true; await element.play(); });
    await page.waitForFunction(() => document.querySelector('audio')?.currentTime > 0);
    assert.equal(await player.evaluate((element) => element.duration), 262.144);
    await player.evaluate((element) => { element.currentTime = 210; });
    await page.waitForFunction(() => document.querySelector('audio')?.currentTime > 210);
    const result = await page.evaluate(async (source) => {
      const partial = await fetch(source, { headers: { Range: 'bytes=524288-524290' } });
      const invalid = await fetch(source, { headers: { Range: 'bytes=999999999-' } });
      const head = await fetch(source, { method: 'HEAD' });
      return {
        partial: [partial.status, partial.headers.get('content-range'), partial.headers.get('cache-control'),
          [...new Uint8Array(await partial.arrayBuffer())]],
        invalid: [invalid.status, invalid.headers.get('content-range')],
        head: [head.status, head.headers.get('content-length'), head.headers.get('accept-ranges')],
        observed: window.rangePlaybackFixture,
      };
    }, url);
    assert.equal(result.observed.wholeReads, 0);
    assert.ok(result.observed.ranges.some(([start, end]) => start === 524288 && end === 524290));
    assert.ok(result.observed.ranges.every(([start, end]) => end - start < 1024 * 1024));
    assert.deepEqual(result.partial, [206, `bytes 524288-524290/${result.observed.size}`, 'no-store',
      [524288, 524289, 524290].map((position) => position % 31 + 112)]);
    assert.deepEqual(result.invalid, [416, `bytes */${result.observed.size}`]);
    assert.deepEqual(result.head, [200, String(result.observed.size), 'bytes']);

    // Give the first bytes immediately, then reuse one SDK file connection for several Wire2 chunks.
    const large = await page.evaluate(async (source) => {
      const start = 500123;
      const end = 2000122;
      const block = 256 * 1024;
      const state = window.rangePlaybackFixture;
      const recorded = state.ranges.length;
      const response = await fetch(source, { headers: { Range: 'bytes=' + start + '-' + end } });
      const bytes = new Uint8Array(await response.arrayBuffer());
      return {
        status: response.status,
        total: bytes.length,
        matches: bytes.every((byte, index) => byte === (start + index) % 31 + 112),
        reads: state.ranges.slice(recorded).filter(([offset, last]) =>
          offset >= start && last <= end && (offset - start) % block === 0),
      };
    }, url);
    assert.deepEqual(large, {
      status: 206, total: 1500000, matches: true,
      reads: [[500123, 762266], [762267, 1810842], [1810843, 2000122]],
    });

    const previousPage = await page.evaluate(async (source) => {
      const postMessage = MessagePort.prototype.postMessage;
      // Advertise the earlier page protocol while the current Worker handles the request.
      MessagePort.prototype.postMessage = function (data, ...rest) {
        if (data?.mime === 'audio/wav' && data.maxRangeBytes) {
          return postMessage.call(this, { size: data.size, mime: data.mime }, ...rest);
        }
        return postMessage.call(this, data, ...rest);
      };
      try {
        const state = window.rangePlaybackFixture;
        const recorded = state.ranges.length;
        const response = await fetch(source, { headers: { Range: 'bytes=352007-1152006' } });
        return {
          size: (await response.arrayBuffer()).byteLength,
          reads: state.ranges.slice(recorded).filter(([offset, last]) =>
            offset >= 352007 && last <= 1152006 && (offset - 352007) % (256 * 1024) === 0),
        };
      } finally {
        MessagePort.prototype.postMessage = postMessage;
      }
    }, url);
    assert.deepEqual(previousPage, {
      size: 800000, reads: [[352007, 614150], [614151, 876294], [876295, 1138438], [1138439, 1152006]],
    });

    const otherTab = await page.context().newPage();
    await otherTab.goto(page.url());
    await otherTab.waitForFunction(() => navigator.serviceWorker.controller?.scriptURL.endsWith('/im-push-worker.js'),
      undefined, { timeout: 5000 });
    assert.equal(await otherTab.evaluate(async (source) => (await fetch(source, {
      headers: { Range: 'bytes=0-1' },
    })).status, url), 404);
    await otherTab.close();
    assert.equal((await page.request.get(url)).status(), 404);

    await page.evaluate((source) => {
      window.rangePlaybackFixture.hold = 712345;
      window.pendingRange = fetch(source, { headers: { Range: 'bytes=712345-712347' } }).then(
        (response) => response.status, () => 0);
    }, url);
    await page.waitForFunction(() => window.rangePlaybackFixture.ranges.some(([start]) => start === 712345));
    await dialog.getByRole('button', { name: '关闭预览' }).click();
    await dialog.waitFor({ state: 'detached' });
    assert.equal(await page.evaluate(() => window.pendingRange), 404);
    assert.deepEqual(await page.evaluate(() => window.rangePlaybackFixture.aborted), [712345]);
    assert.equal(await page.evaluate(async (source) => (await fetch(source)).status, url), 404);

    await open.click();
    const next = await player.evaluate((element) => element.src);
    assert.notEqual(next, url);
    const denied = await page.evaluate((source) => {
      window.rangePlaybackFixture.deny = true;
      return fetch(source, { headers: { Range: 'bytes=812345-812347' } }).then((response) => response.status);
    }, next);
    assert.equal(denied, 404);
    await dialog.waitFor({ state: 'detached' });
    const alert = page.getByRole('alert');
    await alert.getByText('此附件当前不可读取。', { exact: true }).waitFor();
    assert.equal(await alert.textContent(), '长音频.wav。此附件当前不可读取。');
    assert.equal(await open.evaluate((element) => document.activeElement === element), true);
  }, '?range-playback', {}, `/im/c/conv_${'a'.repeat(64)}`);
});

test('should use byte ranges after opening a conversation from the main IM address', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.waitForFunction(() => !navigator.serviceWorker.controller);
    await page.waitForFunction(() => typeof window.seedPlaybackAttachments === 'function');
    const fixtures = (await mediaFixtures(page)).filter(({ kind }) => kind === 'video');
    await page.evaluate((video) => window.seedPlaybackAttachments(video), fixtures);
    await page.getByRole('button', { name: /Bob/ }).click();
    await page.waitForURL(/\/im\/c\/conv_[a-f0-9]{64}$/);
    const card = page.getByRole('group', { name: '音频附件' });
    await card.getByRole('button', { name: '预览' }).click();
    const player = page.getByRole('dialog', { name: '长音频.wav' }).locator('audio');
    assert.match(await player.evaluate((element) => element.src), /\/im\/media\//);
    await page.waitForFunction(() => document.querySelector('audio')?.readyState >= 1);
    await page.getByRole('button', { name: '关闭预览' }).click();
    const video = page.getByRole('group', { name: '视频附件' });
    await video.getByRole('button', { name: '预览' }).click();
    const videoPlayer = page.getByRole('dialog', { name: fixtures[0].filename }).locator('video');
    assert.match(await videoPlayer.evaluate((element) => element.src), /\/im\/media\//);
    await videoPlayer.evaluate(async (element) => { element.muted = true; await element.play(); });
    await page.waitForFunction(() => document.querySelector('video')?.currentTime > 0);
    assert.equal(await videoPlayer.evaluate((element) => element.videoWidth), 32);
    assert.equal(await page.evaluate(() => window.rangePlaybackFixture.wholeReads), 0);
  }, '?range-playback&playback-attachments', {}, '/im');
});

test('should retry a transient attachment range once without replacing the playback source', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: /Bob/ }).click();
    await page.getByRole('group', { name: '音频附件' }).getByRole('button', { name: '预览' }).click();
    const player = page.getByRole('dialog', { name: '长音频.wav' }).locator('audio');
    const source = await player.evaluate((element) => element.src);
    assert.match(source, /\/im\/media\/[a-f0-9-]{36}$/);
    await player.evaluate(async (element) => { element.muted = true; await element.play(); });
    await page.waitForFunction(() => document.querySelector('audio')?.currentTime > 0);
    const reads = await page.evaluate(async (url) => {
      const state = window.rangePlaybackFixture;
      /** Counts attempts for an exact byte interval independent of player-initiated ranges. */
      async function readRange(start, artificialFailures) {
        const end = start + 2;
        const cursor = state.ranges.length;
        state.failure = { start, remaining: artificialFailures };
        const response = await fetch(url, { headers: { Range: 'bytes=' + start + '-' + end } });
        return { status: response.status, bytes: [...new Uint8Array(await response.arrayBuffer())],
          attempts: state.ranges.slice(cursor).filter(([first, last]) => first === start && last === end).length };
      }
      return { recovered: await readRange(912345, 1), failed: await readRange(1212345, 3), wholeReads: state.wholeReads };
    }, source);
    assert.deepEqual(reads, {
      recovered: { status: 206, bytes: [912345, 912346, 912347].map((position) => position % 31 + 112), attempts: 2 },
      failed: { status: 502, bytes: [], attempts: 2 },
      wholeReads: 0,
    });
    assert.equal(await player.evaluate((element) => element.src), source);

    const dialog = page.getByRole('dialog', { name: '长音频.wav' });
    const close = dialog.getByRole('button', { name: '关闭预览' });
    const cancelledAt = 1512345;
    await close.evaluate((button, { source, cancelledAt }) => {
      window.rangePlaybackFixture.failure = {
        start: cancelledAt, remaining: 1, onFailure: () => setTimeout(() => button.click(), 0),
      };
      window.pendingRange = fetch(source, { headers: { Range: 'bytes=' + cancelledAt + '-' + (cancelledAt + 2) } })
        .then((response) => response.status);
    }, { source, cancelledAt });
    await dialog.waitFor({ state: 'detached' });
    assert.deepEqual(await page.evaluate(async (start) => {
      const status = await window.pendingRange;
      await new Promise((resolve) => setTimeout(resolve, 300));
      return { status, attempts: window.rangePlaybackFixture.ranges.filter(([first]) => first === start).length };
    }, cancelledAt), { status: 404, attempts: 1 });
  }, '?range-playback', {}, `/im/c/conv_${'a'.repeat(64)}`);
});

test('should stream attachment ranges from an IM conversation while preserving another app’s root worker', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.evaluate(() => navigator.serviceWorker.register('/__other-app-worker.js', { scope: '/' }));
    await page.waitForFunction(() => navigator.serviceWorker.controller?.scriptURL.endsWith('/__other-app-worker.js'));
    await page.getByRole('button', { name: /Bob/ }).click();
    await page.getByRole('group', { name: '音频附件' }).getByRole('button', { name: '预览' }).click();
    const player = page.getByRole('dialog', { name: '长音频.wav' }).locator('audio');
    const source = await player.evaluate((element) => element.src);
    assert.match(source, /\/im\/media\/[a-f0-9-]{36}$/);
    await player.evaluate(async (element) => { element.muted = true; await element.play(); });
    await page.waitForFunction(() => document.querySelector('audio')?.currentTime > 0);
    const { registrations, wholeReads } = await page.evaluate(async () => ({
      registrations: Object.fromEntries((await navigator.serviceWorker.getRegistrations()).map((registration) =>
        [new URL(registration.scope).pathname, new URL(registration.active.scriptURL).pathname])),
      wholeReads: window.rangePlaybackFixture.wholeReads,
    }));
    assert.deepEqual(registrations, { '/': '/__other-app-worker.js', '/im/': '/im-push-worker.js' });
    assert.equal(wholeReads, 0);
  }, '?range-playback', {}, `/im/c/conv_${'a'.repeat(64)}`);
});

test('should stream from the scoped IM entry without registering a root worker', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: /Bob/ }).click();
    await page.getByRole('group', { name: '音频附件' }).getByRole('button', { name: '预览' }).click();
    const player = page.getByRole('dialog', { name: '长音频.wav' }).locator('audio');
    assert.match(await player.evaluate((element) => element.src), /\/im\/media\/[a-f0-9-]{36}$/);
    await player.evaluate(async (element) => { element.muted = true; await element.play(); });
    await page.waitForFunction(() => document.querySelector('audio')?.currentTime > 0);
    const { registrations, wholeReads } = await page.evaluate(async () => ({
      registrations: (await navigator.serviceWorker.getRegistrations()).map((registration) => new URL(registration.scope).pathname),
      wholeReads: window.rangePlaybackFixture.wholeReads,
    }));
    assert.deepEqual(registrations, ['/im/']);
    assert.equal(wholeReads, 0);
  }, '?range-playback', {}, '/im/');
});

test('should preserve an existing root worker when history changes an unscoped IM document URL', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.evaluate(() => navigator.serviceWorker.register('/__other-app-worker.js', { scope: '/' }));
    await page.waitForFunction(() => navigator.serviceWorker.controller?.scriptURL.endsWith('/__other-app-worker.js'));
    await page.getByRole('button', { name: /Bob/ }).click();
    await page.waitForURL(/\/im\/c\/conv_[a-f0-9]{64}$/);
    await page.getByRole('group', { name: '音频附件' }).getByRole('button', { name: '预览' }).click();
    const player = page.getByRole('dialog', { name: '长音频.wav' }).locator('audio');
    assert.match(await player.evaluate((element) => element.src), /^blob:/);
    assert.deepEqual(await page.evaluate(async () => ({
      roots: (await navigator.serviceWorker.getRegistrations()).map((registration) => new URL(registration.scope).pathname),
      controller: new URL(navigator.serviceWorker.controller.scriptURL).pathname,
      wholeReads: window.rangePlaybackFixture.wholeReads,
    })), { roots: ['/'], controller: '/__other-app-worker.js', wholeReads: 1 });
  }, '?range-playback', {}, '/im');
});

test('should use a whole-file preview when another app owns the exact IM worker scope', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.evaluate(() => navigator.serviceWorker.register('/__other-app-worker.js', { scope: '/im/' }));
    await page.waitForFunction(() => navigator.serviceWorker.controller?.scriptURL.endsWith('/__other-app-worker.js'));
    await page.getByRole('button', { name: /Bob/ }).click();
    await page.getByRole('group', { name: '音频附件' }).getByRole('button', { name: '预览' }).click();
    const player = page.getByRole('dialog', { name: '长音频.wav' }).locator('audio');
    assert.match(await player.evaluate((element) => element.src), /^blob:/);
    assert.deepEqual(await page.evaluate(async () => {
      const registration = await navigator.serviceWorker.getRegistration('/im/');
      return { worker: new URL(registration.active.scriptURL).pathname, reads: window.rangePlaybackFixture.wholeReads,
        rootRegistered: Boolean(await navigator.serviceWorker.getRegistration('/')) };
    }), { worker: '/__other-app-worker.js', reads: 1, rootRegistered: false });
  }, '?range-playback', {}, `/im/c/conv_${'a'.repeat(64)}`);
});

test('should stop active attachment playback when the viewer closes or read authorization is withdrawn', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.waitForFunction(() => !!window.attachmentAuthorityFixture);
    const [audio] = (await mediaFixtures(page)).filter(({ kind }) => kind === 'audio');
    await page.evaluate((fixture) => {
      window.seedPlaybackAttachments([fixture]);
      window.attachmentAuthorityFixture.restore();
    }, audio);
    const card = page.getByRole('group', { name: '音频附件' });
    const open = card.getByRole('button', { name: '预览' });
    const dialog = page.getByRole('dialog', { name: audio.filename });
    for (const exit of ['close', 'withdraw']) {
      await open.click();
      const player = await dialog.locator('audio').elementHandle();
      assert.ok(player);
      const url = await player.evaluate(async (media) => {
        media.loop = true;
        media.muted = true;
        await media.play();
        return media.currentSrc;
      });
      assert.match(url, /^blob:/);
      assert.equal(await player.evaluate((media) => media.paused), false);

      if (exit === 'close') await dialog.getByRole('button', { name: '关闭预览' }).click();
      else await page.evaluate(() => window.attachmentAuthorityFixture.withdraw());
      await dialog.waitFor({ state: 'detached' });
      assert.deepEqual(await player.evaluate((media) => ({ paused: media.paused, source: media.getAttribute('src'),
        readyState: media.readyState })), { paused: true, source: null, readyState: 0 }, exit);
      assert.equal(await page.evaluate((source) => fetch(source).then(() => false, () => true), url), true);
      assert.equal(await (exit === 'close' ? open : card).evaluate((element) => document.activeElement === element), true);
      await player.dispose();
    }
  }, '?playback-attachments&attachment-authority');
});

test('should preserve original download bytes after a real browser decoder fails on an attachment', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: /Bob/ }).waitFor();
    const bytes = Buffer.from([0x13, 0x37, 0x80, 0xff, 0x00, 0x2d, 0x3e]);
    const assets = [
      { kind: 'photo', filename: '无法解码的图片.png', mime_type: 'image/png', label: '图片附件' },
      { kind: 'video', filename: '无法解码的视频.mp4', mime_type: 'video/mp4', label: '视频附件' },
    ];
    await page.evaluate((files) => {
      window.seedPlaybackAttachments(files);
      const create = URL.createObjectURL.bind(URL);
      window.previewObjectUrls = [];
      URL.createObjectURL = (blob) => {
        const url = create(blob);
        window.previewObjectUrls.push([blob.type, url]);
        return url;
      };
    }, assets.map((asset) => ({ ...asset, bytes: bytes.toString('base64') })));
    await page.getByRole('button', { name: /Bob/ }).click();
    const draft = page.getByRole('textbox', { name: '消息', exact: true });
    await draft.fill('解码失败后保留的草稿');
    for (const asset of assets) {
      const opener = page.getByRole('group', { name: asset.label }).getByRole('button', { name: '预览' });
      await opener.click();
      const dialog = page.getByRole('dialog', { name: asset.filename });
      await dialog.getByRole('alert').getByText('无法预览此附件。').waitFor();
      assert.equal(await dialog.locator('img, video').count(), 0);
      const previewUrl = await page.evaluate((mimeType) => window.previewObjectUrls.find(([mime]) => mime === mimeType)?.[1], asset.mime_type);
      assert.match(previewUrl, /^blob:/);
      assert.equal(await page.evaluate((source) => fetch(source).then(() => false, () => true), previewUrl), true);
      const action = dialog.getByRole('button', { name: '下载原文件' });
      assert.equal(await action.evaluate((element) => element === document.activeElement), true);
      const downloaded = page.waitForEvent('download');
      await action.click();
      const result = await downloaded;
      assert.equal(result.suggestedFilename(), asset.filename);
      assert.deepEqual(await readFile(await result.path()), bytes);
      await dialog.getByRole('button', { name: '关闭预览' }).click();
      assert.equal(await opener.evaluate((element) => element === document.activeElement), true);
    }
    assert.equal(await draft.inputValue(), '解码失败后保留的草稿');
  }, '?playback-attachments');
});

test('should_decode_an_image_and_save_active_content_as_a_download_in_mobile_chat', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: /Bob/ }).click();
    const photo = page.getByRole('group', { name: '图片附件' });
    await verifyReceivedImagePreview(page, photo, '样图.png', [12, 8]);

    const file = page.getByRole('group', { name: '文件附件' });
    assert.equal(await file.getByRole('button', { name: '预览' }).count(), 0);
    const downloaded = page.waitForEvent('download');
    await file.getByRole('button', { name: '下载' }).click();
    const result = await downloaded;
    assert.equal(result.suggestedFilename(), '原始文件.html');
    assert.equal(await readFile(await result.path(), 'utf8'), '<html><script>window.attachmentExecuted = true</script></html>');
    assert.equal(await page.evaluate(() => window.attachmentExecuted), undefined);
  }, '?attachments');
});

test('should_open_a_private_dialog_beyond_an_empty_filtered_page_in_the_mobile_list', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    const list = page.getByRole('navigation', { name: '会话列表' });
    const more = list.getByRole('button', { name: '加载更多会话' });
    await more.focus();
    await page.keyboard.press('Enter');
    const row = list.getByRole('button', { name: /Bob/ });
    await row.click();
    await page.getByRole('heading', { name: 'Bob', exact: true }).waitFor({ state: 'visible' });
    assert.equal(await more.count(), 0);
  }, '?dialog-pages');
});

test('should keep keyboard control on the mobile dialog list through retry, a filtered page and the final matching row', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    const list = page.getByRole('navigation', { name: '会话列表' });
    const more = list.getByRole('button', { name: '加载更多会话', exact: true });
    const busy = list.getByRole('button', { name: '正在加载会话…', exact: true });
    const filter = page.getByRole('searchbox', { name: '搜索会话' });
    await filter.fill('Bob');
    const row = list.getByRole('button', { name: /Bob/ });
    await more.press('Enter');
    await page.waitForFunction(() => window.dialogPagesFixture.offsets.length === 1);
    assert.equal(await busy.evaluate((button) => button === document.activeElement), true, 'Busy pagination must keep its keyboard focus');
    await page.keyboard.press('Enter');
    assert.deepEqual(await page.evaluate(() => window.dialogPagesFixture.offsets), [73]);
    await page.evaluate(() => window.dialogPagesFixture.reject(new Error('temporary lookup failure')));
    await list.getByRole('alert').getByText('会话加载失败，请重试。').waitFor();
    assert.equal(await more.evaluate((button) => button === document.activeElement), true);
    await page.keyboard.press('Enter');
    await page.waitForFunction(() => window.dialogPagesFixture.offsets.length === 2);
    await page.evaluate(() => window.dialogPagesFixture.finish());
    await more.waitFor();
    assert.equal(await row.count(), 0);
    assert.equal(await more.evaluate((button) => button === document.activeElement), true);

    await page.keyboard.press('Enter');
    await page.waitForFunction(() => window.dialogPagesFixture.offsets.length === 3);
    await page.evaluate(() => window.dialogPagesFixture.finish());
    await row.waitFor();
    await page.waitForFunction(() => document.activeElement?.matches('#conversation-list .conversation-row'));
    assert.equal(await row.evaluate((button) => button === document.activeElement), true);
    assert.deepEqual(await page.evaluate(() => window.dialogPagesFixture.offsets), [73, 73, 81]);
    assert.equal(await more.count(), 0);
    await page.keyboard.press('Enter');
    await page.getByRole('heading', { name: 'Bob', exact: true }).waitFor();
  }, '?dialog-pages&dialog-page-focus');
});

test('should preserve a new focus target when dialog pagination finishes and focus the list when the final page is filtered out', { timeout: 30000 }, async () => {
  for (const moveFocus of [true, false]) {
    await withMobileChat(async (page) => {
      const list = page.getByRole('navigation', { name: '会话列表' });
      const more = list.getByRole('button', { name: '加载更多会话', exact: true });
      const filter = page.getByRole('searchbox', { name: '搜索会话' });
      await filter.fill(moveFocus ? 'Bob' : '没有匹配的会话');
      await more.press('Enter');
      await page.waitForFunction(() => window.dialogPagesFixture.offsets.length === 1);
      await page.evaluate(() => window.dialogPagesFixture.finish());
      await more.waitFor();
      await page.keyboard.press('Enter');
      await page.waitForFunction(() => window.dialogPagesFixture.offsets.length === 2);
      if (moveFocus) await filter.focus();
      await page.evaluate(() => window.dialogPagesFixture.finish());
      await more.waitFor({ state: 'detached' });
      const focusTarget = moveFocus ? filter : list;
      assert.equal(await focusTarget.evaluate((element) => element === document.activeElement), true);
      if (moveFocus) {
        assert.equal(await list.getByRole('button', { name: /Bob/ }).count(), 1);
        assert.equal(await filter.inputValue(), 'Bob');
      } else {
        assert.equal(await list.getByRole('status').innerText(), '没有找到会话。');
      }
    }, '?dialog-pages&dialog-page-focus');
  }
});

test('should drop an unavailable directory result and allow keyboard selection of the remaining same-name contact', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    page.setDefaultTimeout(8_000);
    const filter = page.getByRole('searchbox', { name: '搜索会话' });
    await filter.fill('同名联系人');
    await filter.press('Enter');
    const dialog = page.getByRole('dialog', { name: '新建会话' });
    const query = dialog.getByRole('searchbox', { name: '搜索用户' });
    const results = dialog.getByRole('button', { name: '与 同名联系人 聊天' });
    const revoked = results.filter({ hasText: '@c000000000000012' });
    const available = results.filter({ hasText: '@bob0000000000042' });
    await revoked.waitFor();
    await available.waitFor();
    await page.evaluate(() => window.revokeContactSearchResult());
    await revoked.press('Enter');
    const alert = dialog.getByRole('alert');
    await alert.waitFor();
    assert.equal(await revoked.count(), 0, 'a result whose profile became unavailable must be removed');
    assert.equal(await alert.textContent(), '当前联系人已不可访问。');
    assert.equal(await available.count(), 1);
    assert.equal(await query.inputValue(), '同名联系人');
    assert.equal(await query.evaluate((field) => document.activeElement === field), true);
    await page.keyboard.press('ArrowDown');
    assert.equal(await available.evaluate((button) => document.activeElement === button), true);
    await page.keyboard.press('Enter');
    await dialog.waitFor({ state: 'detached' });
    await page.getByRole('heading', { name: 'Bob', exact: true }).waitFor();
    await page.getByRole('button', { name: '返回会话列表' }).press('Enter');
    assert.equal(await filter.inputValue(), '');
  }, '?contact-revocation');
});

test('should finish opening the selected same-name contact when the displayed group is revoked', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.setViewportSize({ width: 1280, height: 900 });
    await openGroup(page, '成员验收群');
    const groupHeading = page.getByRole('heading', { name: '成员验收群', exact: true });
    await groupHeading.waitFor();
    await page.getByRole('button', { name: '新建会话', exact: true }).click();
    const dialog = page.getByRole('dialog', { name: '新建会话' });
    const query = dialog.getByRole('searchbox', { name: '搜索用户' });
    await query.fill('同名联系人');
    await query.press('Enter');
    const results = dialog.getByRole('button', { name: '与 同名联系人 聊天' });
    await results.filter({ hasText: '@c000000000000012' }).press('Enter');
    await page.waitForFunction(() => typeof window.releaseContactSelection === 'function');
    await page.evaluate(() => window.rosterFixture.revoke());
    await groupHeading.waitFor({ state: 'detached' });
    assert.equal(await dialog.getByRole('status', { name: '联系人搜索状态' }).textContent(), '正在核验联系人…');
    await page.evaluate(() => window.releaseContactSelection());
    await page.getByRole('heading', { name: 'Carol', exact: true }).waitFor();
    assert.equal(await dialog.count(), 0);
    assert.equal(await page.getByRole('heading', { name: 'Bob', exact: true }).count(), 0);
  }, '?group-roster&hold-contact-selection');
});

test('should keep the contact query focused and announce current results while an earlier search is pending', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: '新建会话', exact: true }).click();
    const dialog = page.getByRole('dialog', { name: '新建会话' });
    const input = dialog.getByRole('searchbox', { name: '搜索用户' });
    const status = dialog.getByRole('status', { name: '联系人搜索状态' });
    await input.fill('同名联系人');
    await dialog.getByRole('button', { name: '搜索', exact: true }).press('Enter');
    await page.waitForFunction(() => window.heldContactSearch.length === 1);
    assert.equal(await input.evaluate((field) => field === document.activeElement), true, 'Submitting search must leave the query editable and focused');
    assert.equal(await status.textContent(), '正在搜索联系人…');
    await input.evaluate((field) => field.form.requestSubmit());

    await input.fill('@bob0000000000042');
    await input.press('Enter');
    await page.waitForFunction(() => window.heldContactSearch.some((entry) => entry.query === 'bob0000000000042'));
    assert.deepEqual(await page.evaluate(() => window.heldContactSearch.map(({ query }) => query)), ['同名联系人', 'bob0000000000042']);
    await page.evaluate(() => window.heldContactSearch[1].release());
    const result = dialog.getByRole('button', { name: '与 Bob 聊天', exact: true });
    await result.waitFor();
    assert.equal(await status.textContent(), '找到 1 位联系人。');
    await page.evaluate(() => window.heldContactSearch[0].release());
    await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(resolve)));
    assert.equal(await dialog.getByRole('listitem').count(), 1);
    assert.equal(await input.inputValue(), '@bob0000000000042');
    assert.equal(await input.evaluate((field) => field === document.activeElement), true);
    await page.keyboard.press('ArrowDown');
    assert.equal(await result.evaluate((button) => button === document.activeElement), true);
    await page.keyboard.press('Enter');
    await page.getByRole('heading', { name: 'Bob', exact: true }).waitFor();
    assert.equal(await dialog.count(), 0);
  }, '?held-contact-search');
});

test('should_scroll_the_active_mobile_timeline_and_focus_the_exact_quoted_message_by_keyboard', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    const skip = page.getByRole('link', { name: '跳转到会话列表' });
    await skip.waitFor({ state: 'attached' });
    await page.keyboard.press('Tab');
    assert.equal(await skip.evaluate((element) => element === document.activeElement), true);
    await page.keyboard.press('Enter');
    await page.waitForFunction(() => document.activeElement?.id === 'conversation-list');
    await page.getByRole('button', { name: '新建会话', exact: true }).click();
    const search = page.getByRole('searchbox', { name: '搜索用户' });
    await search.fill('Bob');
    await search.press('Enter');
    const contact = page.getByRole('button', { name: '与 Bob 聊天' });
    assert.equal(await contact.getByText('@bob0000000000042').textContent(), '@bob0000000000042');
    await contact.click();
    await page.getByRole('textbox', { name: '消息', exact: true }).fill('移动端草稿');
    const timeline = page.getByRole('log', { name: '聊天记录' });
    const jump = timeline.getByRole('button', { name: '跳转到原消息：最初的引用片段' });
    await jump.focus();
    const before = await timeline.evaluate((element) => element.scrollTop);
    assert.ok(before > 0);

    await page.keyboard.press('Enter');
    await page.waitForFunction(() => document.activeElement?.getAttribute('data-message-sequence') === '8');
    const after = await timeline.evaluate((element) => ({
      scroll: element.scrollTop,
      top: element.getBoundingClientRect().top,
      bottom: element.getBoundingClientRect().bottom,
      original: document.activeElement.getBoundingClientRect().toJSON(),
    }));
    assert.ok(after.scroll < before);
    assert.ok(after.original.top >= after.top && after.original.bottom <= after.bottom);
    assert.equal(await page.getByRole('textbox', { name: '消息', exact: true }).inputValue(), '移动端草稿');
    await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))));
    const latest = page.getByRole('button', { name: '返回最新', exact: true });
    assert.equal(await latest.count(), 1, 'A jump to an already-loaded quote must offer a return to the end');
    await latest.press('Enter');
    assert.equal(await latest.count(), 0);
    assert.equal(await timeline.evaluate((element) => element === document.activeElement
      && element.scrollTop + element.clientHeight >= element.scrollHeight - 8), true);
    assert.equal(await timeline.locator('article[data-message-sequence="8"]').count(), 1);
    assert.equal(await page.getByRole('textbox', { name: '消息', exact: true }).inputValue(), '移动端草稿');
    await skip.focus();
    await page.keyboard.press('Enter');
    await page.waitForFunction(() => document.activeElement?.matches('.conversation-row.is-selected'));
    assert.equal(await timeline.isVisible(), false);
    await page.keyboard.press('Enter');
    assert.equal(await page.getByRole('textbox', { name: '消息', exact: true }).inputValue(), '移动端草稿');
  });
});

test('should_restore_a_terminal_failed_send_by_keyboard_without_queuing_another_send', { timeout: 30000 }, async () => {
  await withMobileChat(async (page) => {
    await page.getByRole('button', { name: /Bob/ }).click();
    const input = page.getByRole('textbox', { name: '消息', exact: true });
    await input.fill('稍后编辑这条失败消息');
    await input.press('Enter');
    const failed = page.getByRole('article', { name: '发送失败的消息' });
    await failed.getByText('没有发送权限', { exact: true }).waitFor();
    assert.equal(await failed.getByText('稍后编辑这条失败消息', { exact: true }).count(), 1);

    const edit = failed.getByRole('button', { name: '编辑重发' });
    await edit.focus();
    await page.keyboard.press('Enter');
    await failed.waitFor({ state: 'detached' });
    assert.equal(await input.inputValue(), '稍后编辑这条失败消息');
    assert.equal(await input.evaluate((element) => element === document.activeElement), true);
    assert.equal(await page.locator('#root').getAttribute('data-queued'), '1');
  });
});
