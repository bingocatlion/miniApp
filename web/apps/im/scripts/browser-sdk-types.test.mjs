import assert from 'node:assert/strict';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { test } from 'node:test';
import ts from 'typescript';

test('should type-check optional Wire2 group and message operations in both public TypeScript entrances', async () => {
  const directory = await mkdtemp(join(tmpdir(), 'mp-im-wasm-types-'));
  try {
    const fixture = join(directory, 'contract.mts');
    const sdk = new URL('../../../../sdk/bindings-wasm/', import.meta.url);
    const entries = ['types/index.js', 'typescript/index.js'].map((entry) => fileURLToPath(new URL(entry, sdk)));
    await writeFile(fixture, `
      import type { MessagingClient, Wire2MessageTarget } from ${JSON.stringify(entries[0])};
      import type { MessagingClient as LegacyClient, Wire2MessageTarget as LegacyTarget } from ${JSON.stringify(entries[1])};

      type OptionalOperation = 'createWire2BasicGroup' | 'getCurrentBasicGroup'
        | 'changeWire2BasicGroupMembership' | 'queueWire2TextReply' | 'queueWire2TextEdit'
        | 'queueWire2Reaction' | 'queueWire2Retract';
      export const frozenOperations: Pick<MessagingClient, OptionalOperation> = {};
      export const frozenLegacyOperations: Pick<LegacyClient, OptionalOperation> = {};

      export async function readAttachmentInterval(client: MessagingClient | LegacyClient, signal: AbortSignal) {
        const args = ['https://im.example.test', 'app', 'device', new Uint8Array(32),
          () => new Uint8Array(64), 'file', '262145', 'audio/wav'] as const;
        const bytes: Uint8Array = await client.downloadWire2AttachmentRange(...args, '262142', '262144', signal);
        // @ts-expect-error Wire2 attachment positions use decimal strings.
        await client.downloadWire2AttachmentRange(...args, 262142, '262144', signal);
        return bytes;
      }

      export async function verify(client: MessagingClient | LegacyClient, operation: string) {
        const member = '9007199254740994';
        const group = await client.createWire2BasicGroup?.(operation, '群聊', [member]);
        if (group?.state !== 'created') return;
        const current = await client.getCurrentBasicGroup?.(group.groupId);
        const groupId: string = current?.groupId ?? group.groupId;
        const roster = await client.getWire2BasicGroupRoster(groupId);
        const changed = await client.changeWire2BasicGroupMembership?.(operation, groupId, member, 'invite');
        if (changed?.state === 'completed') {
          const revision: string = changed.memberRevision;
          if (revision === roster.memberRevision) return;
        }
        const conversation = 'chat:' + groupId;
        const target: Wire2MessageTarget & LegacyTarget = {
          authorId: member, randomId: '9007199254740996', sequence: '9007199254740997',
        };
        await client.queueWire2TextReply?.(conversation, operation, target.sequence, '回复');
        await client.queueWire2TextEdit?.(conversation, operation, target, '编辑');
        await client.queueWire2Reaction?.(conversation, operation, target, '👍', false);
        await client.queueWire2Retract?.(conversation, operation, target);
        // @ts-expect-error Reply sequences are exact decimal strings.
        await client.queueWire2TextReply?.(conversation, operation, 9007199254740997, '回复');
        // @ts-expect-error Membership changes accept only the documented actions.
        await client.changeWire2BasicGroupMembership?.(operation, groupId, member, 'delete');
      }
    `);
    const program = ts.createProgram([fixture], { strict: true, noEmit: true, types: [],
      module: ts.ModuleKind.NodeNext, target: ts.ScriptTarget.ES2022 });
    const errors = ts.getPreEmitDiagnostics(program).map(({ code, messageText }) =>
      `TS${code}: ${ts.flattenDiagnosticMessageText(messageText, '\n')}`);
    assert.deepEqual(errors, []);
  } finally { await rm(directory, { recursive: true, force: true }); }
});
