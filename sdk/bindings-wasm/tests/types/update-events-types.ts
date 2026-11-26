import type {
  DialogId,
  MessagingClient,
  PeerId,
  SdkDialogPage,
  SdkDialogSummary,
  SdkDialogUpdatedPayload,
  SdkUpdateEvent,
  SdkUpdateListener,
} from '../../types/index';

export function decodeDialogUpdatedPayload(
  event: SdkUpdateEvent,
): SdkDialogUpdatedPayload | null {
  if (event.kind !== 'dialog_updated') {
    return null;
  }

  const payload = JSON.parse(event.payloadJson) as SdkDialogUpdatedPayload;
  return payload.kind === 'dialog_updated' ? payload : null;
}

export const dialogUpdateListener: SdkUpdateListener = (event) => {
  const payload = decodeDialogUpdatedPayload(event);
  if (payload == null) {
    return;
  }

  const dialog = payload.dialog;
  const sortKey: number = dialog.is_pinned
    ? dialog.pinned_order
    : dialog.updated_at;
  const unreadBadge: number = dialog.unread_count + dialog.unread_mentions;
  const dialogKey = `${dialog.app_id}:${dialog.peer_type}:${dialog.peer_id}`;
  const readPosition: string | undefined = payload.positions?.read_inbox_max;

  void sortKey;
  void unreadBadge;
  void dialogKey;
  void readPosition;
};

export function installDialogUpdateListener(
  client: Pick<MessagingClient, 'set_update_listener'>,
): void {
  client.set_update_listener(dialogUpdateListener);
  client.set_update_listener(null);
}

export async function loadTypedDialogPage(
  client: Pick<
    MessagingClient,
    'get_local_dialogs_page' | 'get_local_dialog' | 'get_local_dialog_by_id'
  >,
  peer: PeerId,
  dialogId: DialogId,
): Promise<SdkDialogSummary | null> {
  const page: SdkDialogPage = await client.get_local_dialogs_page(0, 50, 0);
  const first = page.dialogs[0] ?? null;
  const nextOffset: number | null | undefined = page.next_offset;
  const byPeer: SdkDialogSummary | null = await client.get_local_dialog(peer);
  const byId: SdkDialogSummary | null = await client.get_local_dialog_by_id(dialogId);

  if (first != null) {
    const key: string = first.dialog_id.key;
    const peerTypeName: string = first.peer_type_name;
    const unreadBadge: number = first.unread_count + first.unread_mentions;
    const messagePosition: bigint = first.top_message;
    const readPositions: [bigint, bigint] = [first.read_inbox_max, first.read_outbox_max];
    void key;
    void peerTypeName;
    void unreadBadge;
    void messagePosition;
    void readPositions;
  }

  void nextOffset;
  void byPeer;
  return byId;
}
