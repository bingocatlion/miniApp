import { useEffect, useMemo, useState } from 'react';
import { PrivatePeerUnavailableError, type PrivateMessage, type PrivateMessagingPort, type PrivatePeer } from './contracts';

const emptyProfiles: ReadonlyMap<string, PrivatePeer | null> = new Map();
const profileBatchSize = 8;

/** Reads an exact public profile and distinguishes explicit unavailability from a temporary lookup failure. */
async function readAuthor(port: PrivateMessagingPort, userId: string): Promise<PrivatePeer | null | undefined> {
  try {
    const profile = await port.verifyPeer(userId);
    return profile.userId === userId ? profile : null;
  } catch (error) {
    if (error instanceof PrivatePeerUnavailableError) return null;
    console.debug('im_group_message_author_unavailable');
    return undefined;
  }
}

/** Resolves sender names without delaying history. A different group or connection gets a new lookup scope. */
export function useGroupMessageAuthors(reference: string | null, messages: readonly PrivateMessage[], port: PrivateMessagingPort) {
  const session = useMemo(() => reference === null ? null : {
    reference, port, reads: new Map<string, Promise<PrivatePeer | null | undefined>>(),
  }, [reference, port]);
  const authorIds = useMemo(() => reference === null ? '' : [...new Set(messages
    .filter((message) => !message.outgoing).map((message) => message.authorId))].sort().join(','), [messages, reference]);
  const [resolved, setResolved] = useState<{ session: NonNullable<typeof session>; profiles: ReadonlyMap<string, PrivatePeer | null> } | null>(null);
  const firstSequence = messages[0]?.sequence;
  const lastSequence = messages.at(-1)?.sequence;

  useEffect(() => {
    if (!session || !authorIds) return;
    const activeSession = session;
    let current = true;
    const authors = authorIds.split(',');

    /** Reuses author requests across overlapping history reads and ignores retired selections. */
    async function loadAuthors() {
      for (let offset = 0; current && offset < authors.length; offset += profileBatchSize) {
        await Promise.all(authors.slice(offset, offset + profileBatchSize).map(async (userId) => {
          let request = activeSession.reads.get(userId);
          if (!request) {
            request = readAuthor(activeSession.port, userId).then((profile) => {
              if (profile === undefined) activeSession.reads.delete(userId);
              return profile;
            });
            activeSession.reads.set(userId, request);
          }
          const profile = await request;
          if (!current || profile === undefined) return;
          setResolved((previous) => {
            const profiles = previous?.session === activeSession ? previous.profiles : emptyProfiles;
            if (profiles.has(userId)) return previous;
            return { session: activeSession, profiles: new Map(profiles).set(userId, profile) };
          });
        }));
      }
    }

    void loadAuthors();
    return () => { current = false; };
  }, [authorIds, firstSequence, lastSequence, session]);

  return resolved?.session === session ? resolved.profiles : emptyProfiles;
}
