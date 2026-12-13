/** Periodically rechecks Auth without renewing credentials, returning an idempotent stop operation. */
export function observeAuthorizationLoss(verify: () => Promise<boolean>, onLost: () => void): () => void {
  let pending = false;
  let active = true;
  /** Cancels future checks and makes any in-flight response obsolete. */
  const stop = () => { active = false; clearInterval(timer); };
  const timer = setInterval(() => {
    if (pending || !active) return;
    pending = true;
    void Promise.resolve().then(verify)
      .then((valid) => { if (active && !valid) { stop(); onLost(); } })
      .catch(() => console.debug('im_authority_check_unavailable'))
      .finally(() => { pending = false; });
  }, 15_000);
  return stop;
}
