// Whether the focused element takes text, reported to the browser process (`ipc.rs`, `/editable`).
//
// The window cannot see a renderer's focus, and a pre-key event cannot wait for an answer — so the
// answer has to be *here* before the key arrives. The page therefore reports every change instead of
// answering a question: bare `s`, `d`, `z` are the page's while a caret is in a field, and the whole
// judgement of "is this a field" lives in one function below.
(() => {
  if (window.__skiff_editable_report) return

  // The input types with a caret. A checkbox is a form control with none, and `d` next to one is a
  // scroll rather than a letter.
  const TEXTUAL = new Set([
    'text',
    'search',
    'url',
    'tel',
    'email',
    'password',
    'number',
    'date',
    'datetime-local',
    'month',
    'week',
    'time',
  ])

  /** An element that a key would type into. */
  function takes_text(el) {
    if (!el || !el.tagName) return false
    if (el.disabled === true || el.readOnly === true) return false
    if (el.tagName === 'TEXTAREA') return true
    if (el.tagName === 'INPUT') return TEXTUAL.has(String(el.type || 'text').toLowerCase())
    // A caret anywhere inside a `contenteditable` host is the host's caret.
    return el.isContentEditable === true
  }

  /** The focused element, through shadow roots and same-origin frames. A frame we cannot read answers
   * `true` — its field still has the keys and cannot say so from here — and a closed shadow root is
   * invisible even here, so its host answers for it. */
  function editable() {
    if (document.designMode === 'on') return true
    let el = document.activeElement
    while (el) {
      if (el.shadowRoot && el.shadowRoot.activeElement) {
        el = el.shadowRoot.activeElement
        continue
      }
      if (el.tagName === 'IFRAME' || el.tagName === 'FRAME') {
        let inside = null
        try {
          inside = el.contentDocument ? el.contentDocument.activeElement : null
        } catch (error) {
          // Cross-origin: the document is not ours to read, and the keys reach it all the same.
          inside = null
        }
        if (!inside) return true
        el = inside
        continue
      }
      break
    }
    return takes_text(el)
  }

  let last = false
  let sent = false

  /** One report per change: a page that types is a page that must not send on every keypress. */
  function send(value) {
    if (sent && value === last) return
    last = value
    sent = true
    window.__skiff_editable = value
    try {
      window.dispatchEvent(new CustomEvent('skiff-insert', { detail: value }))
    } catch (error) {
      // An old engine without CustomEvent cannot paint the mode, but the key gate still gets its report.
    }
    if (window.__skiff_invoke) {
      window.__skiff_invoke(0, JSON.stringify({ verb: '/editable', value }))
    }
  }

  function report() {
    send(editable())
  }

  /** The focused text element, through shadow roots and same-origin frames; a cross-origin frame
   * itself is returned so Escape can still release it. `null` when focus is not in a field. */
  function activeTextElement() {
    if (document.designMode === 'on') return null
    let el = document.activeElement
    while (el) {
      if (el.shadowRoot && el.shadowRoot.activeElement) {
        el = el.shadowRoot.activeElement
        continue
      }
      if (el.tagName === 'IFRAME' || el.tagName === 'FRAME') {
        let inside = null
        try {
          inside = el.contentDocument ? el.contentDocument.activeElement : null
        } catch {
          inside = null
        }
        if (inside) {
          el = inside
          continue
        }
        return el
      }
      break
    }
    return takes_text(el) ? el : null
  }

  // Escape leaves insert mode: a field with the caret gives it up and reports focus gone, so the
  // key gate and the status bar return to normal together. Capture phase, so the page's own
  // input handlers cannot keep the caret stuck after the key.
  document.addEventListener(
    'keydown',
    (event) => {
      if (event.key !== 'Escape' || event.defaultPrevented) return
      const target = activeTextElement()
      if (!target) return
      // The omnibar's field, the comment editor and the index search bar own Esc: they close
      // their own panel or leave their results walk; the page must not blur them first.
      if (target.closest && (target.closest('#__skiff_omnibar') || target.closest('.comment-card') || target.closest('.index-search'))) return
      event.preventDefault()
      event.stopPropagation()
      try {
        target.blur()
      } catch {
        /* an element without focus is already out of insert mode */
      }
      report()
    },
    true,
  )

  // `focusin`/`focusout` bubble, unlike `focus`/`blur`, so one listener each covers the page. The
  // `focusout` one is deferred a task: at that moment the old element is still the active one.
  document.addEventListener('focusin', report, true)
  document.addEventListener('focusout', () => setTimeout(report, 0), true)

  // A page that makes the focused control read-only, or drops `contenteditable`, changes the answer
  // with no focus event at all. Every such attribute anywhere is one compare against the last report.
  new MutationObserver(report).observe(document, {
    attributes: true,
    attributeFilter: ['contenteditable', 'disabled', 'readonly', 'type'],
    subtree: true,
  })

  // A page that is not on screen has no caret to protect, and no `focusout` says so — a tab switch
  // would otherwise leave `true` behind for the next page the window shows.
  window.addEventListener('blur', () => send(false))
  document.addEventListener('visibilitychange', () => (document.hidden ? send(false) : report()))

  // Installed means "nothing is focused yet": a fresh document must clear what the last one left.
  report()

  /** Whether an element is on screen: `i` must not put the caret in a field nobody can see. */
  function shown(el) {
    const rect = el.getBoundingClientRect()
    if (rect.width < 1 || rect.height < 1) return false
    const st = getComputedStyle(el)
    return st.visibility !== 'hidden' && st.display !== 'none'
  }

  /**
   * `i` — put the caret in the page's first field, which is the one thing a reader wants that the
   * mouse is the only way to do otherwise.
   *
   * The predicate is the one above: a field is a field here for the same reason it is a field for
   * `take()`, so `i` cannot land on an element that then refuses to swallow the next key. `mudra` asked
   * which one when a page had several; skiff takes the first, in document order, because a picker is a
   * mode and this is a keystroke.
   */
  window.__skiff_focus_field = () => {
    for (const el of document.querySelectorAll(
      'input,textarea,select,[contenteditable=""],[contenteditable=true],[contenteditable=plaintext-only]',
    )) {
      if (!takes_text(el) || !shown(el)) continue
      el.focus()
      try {
        el.select()
      } catch (error) {
        // A `select()` the element does not offer is not a failure to focus it.
      }
      return true
    }
    if (window.__skiff_message) window.__skiff_message('no input on page')
    return false
  }

  /** Whether an element is a text field for hint activation and `i`. */
  window.__skiff_is_text_field = (el) => takes_text(el)

  /** Focus a text field (the hint picker's insert path): focus and select like `i`. */
  window.__skiff_focus_element = (el) => {
    if (!takes_text(el)) return false
    el.focus()
    try {
      el.select()
    } catch (error) {
      // Same rule as `i`: a field without select is still focused.
    }
    return true
  }

  window.__skiff_editable_report = true
})()
