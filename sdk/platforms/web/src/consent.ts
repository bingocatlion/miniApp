export interface HostConsentPrompt {
  app: { name: string; icon?: string }
  scopes: { scope: string; title: string; description: string }[]
}

export type HostConsentDecision = { decision: 'deny' } | { decision: 'approve'; granted_scopes: string[] }

/** Presents the issuer's localized scope descriptions in the trusted host document. */
export function showConsent(prompt: HostConsentPrompt, signal: AbortSignal): Promise<HostConsentDecision> {
  if (signal.aborted) return Promise.resolve({ decision: 'deny' })
  const host = document.body
  if (!host) return Promise.reject(new Error('Host document is unavailable'))
  return new Promise((resolve, reject) => {
    const chinese = navigator.language.toLowerCase().startsWith('zh')
    const dialog = document.createElement('dialog')
    dialog.setAttribute('aria-label', chinese ? '小程序授权' : 'Mini-program authorization')
    dialog.dataset.mpConsent = ''
    const title = document.createElement('h2')
    title.textContent = prompt.app.name
    const form = document.createElement('form')
    const scopes = prompt.scopes.map(scope => {
      const label = document.createElement('label')
      const choice = document.createElement('input')
      choice.type = 'checkbox'
      choice.name = 'scope'
      choice.value = scope.scope
      const description = document.createElement('small')
      description.textContent = scope.description
      label.append(choice, ` ${scope.title} `, description)
      const row = document.createElement('p')
      row.append(label)
      form.append(row)
      return choice
    })
    const deny = document.createElement('button')
    deny.type = 'button'
    deny.textContent = chinese ? '拒绝' : 'Deny'
    const approve = document.createElement('button')
    approve.type = 'submit'
    approve.textContent = chinese ? '允许所选权限' : 'Allow selected permissions'
    form.append(deny, ' ', approve)
    dialog.append(title, form)

    function cleanup() {
      signal.removeEventListener('abort', cancelled)
      dialog.removeEventListener('close', cancelled)
      dialog.remove()
    }
    function cancelled() {
      cleanup()
      resolve({ decision: 'deny' })
    }
    signal.addEventListener('abort', cancelled, { once: true })
    dialog.addEventListener('close', cancelled, { once: true })
    dialog.addEventListener('cancel', event => {
      event.preventDefault()
      cancelled()
    }, { once: true })
    deny.addEventListener('click', cancelled, { once: true })
    form.addEventListener('submit', event => {
      event.preventDefault()
      cleanup()
      resolve({ decision: 'approve', granted_scopes: scopes.filter(scope => scope.checked).map(scope => scope.value) })
    }, { once: true })
    host.append(dialog)
    try {
      dialog.showModal()
      deny.focus()
    } catch (error) {
      cleanup()
      reject(error)
    }
  })
}

/** Adds the default presentation only when the browser host has supplied no consent port. */
export function withConsentUi<Ports>(ports: Ports): Ports {
  if (!ports || typeof ports !== 'object' || typeof document === 'undefined' || 'showConsent' in ports) return ports
  return Object.create(ports, { showConsent: { value: showConsent } }) as Ports
}
