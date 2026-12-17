// The page half of `b` (fill password): find the login form, ask the extension host for the
// credentials, and type them the way a user would. Nothing here knows about Bitwarden — the page
// only asks `/fill_password` (docs/EXTENSIONS.md §3), and whichever guest declared
// `skiff:fill_password` answers. The value crosses this script once and is never stored.
(function () {
  if (window.__skiff_fill_password) return;

  const flash = (text) => {
    if (window.__skiff_message) window.__skiff_message(text);
  };

  const isShown = (el) => {
    const r = el.getBoundingClientRect();
    const st = getComputedStyle(el);
    return r.width > 0 && r.height > 0 && st.visibility !== 'hidden' && st.display !== 'none';
  };

  // Walk shadow roots too: an input inside a component's shadow tree is still the login form.
  function deepQueryAll(selector, root = document, out = []) {
    let found;
    try {
      found = root.querySelectorAll(selector);
    } catch {
      found = [];
    }
    for (const el of found) out.push(el);
    let all;
    try {
      all = root.querySelectorAll('*');
    } catch {
      all = [];
    }
    for (const el of all) {
      if (el.shadowRoot) deepQueryAll(selector, el.shadowRoot, out);
    }
    return out;
  }

  // Every framework with a value tracker (React first among them) ignores a plain `el.value = x`:
  // the write has to go through the prototype's own setter, then announce itself like a keystroke.
  function setValueLikeTyping(el, value) {
    const proto = el instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
    const setter = Object.getOwnPropertyDescriptor(proto, 'value')?.set;
    if (setter) setter.call(el, value);
    else el.value = value;
    el.dispatchEvent(new Event('input', { bubbles: true }));
    el.dispatchEvent(new Event('change', { bubbles: true }));
  }

  function passwordField() {
    const fields = deepQueryAll('input[type="password"]').filter(isShown);
    // The focused one wins: a form can carry several (login + confirm).
    return fields.find((el) => el === document.activeElement || el === document.activeElement?.shadowRoot?.activeElement) || fields[0] || null;
  }

  function usernameField(pw) {
    const inputs = deepQueryAll('input[type="text"], input[type="email"], input:not([type])').filter(isShown);
    if (!inputs.length) return null;
    // The closest text input BEFORE the password field: that is the login form's.
    const before = inputs.filter((el) => pw.compareDocumentPosition(el) & Node.DOCUMENT_POSITION_PRECEDING);
    return before[before.length - 1] || null;
  }

  // `/fill_password` may wait 15 s for a password manager; the browser process answers on a worker
  // thread and resolves this promise later (ipc::received).
  function ask(request) {
    return new Promise((resolve) => {
      if (!window.__skiff_invoke || !window.__skiff_on_answer || !window.__skiff_id) {
        resolve({ ok: false, err: 'no channel' });
        return;
      }
      const id = window.__skiff_id();
      let done = false;
      window.__skiff_on_answer((got, payload) => {
        if (done || got !== id) return;
        done = true;
        resolve(payload);
      });
      window.__skiff_invoke(id, JSON.stringify(request));
    });
  }

  window.__skiff_fill_password = async function () {
    const pw = passwordField();
    if (!pw) {
      flash('no password field on this page');
      return { ok: false, err: 'no password field on this page' };
    }
    const user = usernameField(pw);
    // A filled-in username is the only disambiguator a keyboard has when the vault holds several
    // entries for one host.
    const res = await ask({
      verb: '/fill_password',
      url: location.href,
      user_hint: (user && user.value) || '',
    });
    if (!res || res.ok === false) {
      const err = (res && res.err) || 'fill failed';
      flash(err);
      return { ok: false, err };
    }
    const answer = res.answer || {};
    if (answer.ok === false) {
      const err = answer.err || 'fill failed';
      flash(err);
      return answer;
    }
    if (!answer.password) {
      flash('no password in the answer');
      return { ok: false, err: 'no password in the answer' };
    }
    setValueLikeTyping(pw, answer.password);
    if (answer.user && user && !user.value) setValueLikeTyping(user, answer.user);
    pw.focus();
    const extra = answer.matched > 1 ? ` (${answer.matched} entries, took ${answer.user || '?'})` : '';
    flash(`filled ${answer.name || answer.user || 'password'}${extra}`);
    return answer;
  };
})();
