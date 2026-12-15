// The omnibar's command-line engine: a registry of commands, a parser for `<command> <arg>`,
// and an asynchronous completion interface independent of the panel that draws it.
//
// A command is one object:
//   { name, desc, placeholder, complete(arg, ctx), preview(arg, ctx), run(arg, item, ctx),
//     delay, takesArg }
// `complete` may return a list (or a Promise of one) of rows `{ label, desc, value, kind }`;
// `preview` is the synchronous cached half the omnibar paints on the keystroke while `complete`
// is in flight. `run` is called after the panel closes. Any page script (or the panel) can add
// a command with `window.__skiff_commands.define(...)`; the config's `commands { }` group adds
// URL-template commands through the same registry.
(() => {
  if (globalThis.__skiff_commands) return

  const registry = new Map()

  function define(spec) {
    if (!spec || typeof spec.name !== 'string' || !spec.name.trim()) return false
    const name = spec.name.trim()
    const command = {
      name,
      desc: typeof spec.desc === 'string' ? spec.desc : '',
      placeholder:
        typeof spec.placeholder === 'function'
          ? spec.placeholder
          : typeof spec.placeholder === 'string'
            ? () => spec.placeholder
            : () => '',
      complete: typeof spec.complete === 'function' ? spec.complete : null,
      preview: typeof spec.preview === 'function' ? spec.preview : null,
      run: typeof spec.run === 'function' ? spec.run : null,
      delay: typeof spec.delay === 'number' && spec.delay > 0 ? spec.delay : 0,
      takesArg: spec.takesArg !== false,
    }
    registry.set(name, command)
    return true
  }

  function undefine(name) {
    return registry.delete(String(name || ''))
  }

  function get(name) {
    return registry.get(String(name || '')) || null
  }

  function list() {
    return [...registry.values()]
  }

  // Commands are single tokens; the first whitespace separates name and argument. A leading
  // `:` is tolerated so a line pasted with the old prompt still parses.
  function parse(line) {
    let text = String(line == null ? '' : line)
    if (text.startsWith(':')) text = text.slice(1)
    const space = text.search(/\s/)
    const hasSpace = space >= 0
    const name = hasSpace ? text.slice(0, space) : text
    const arg = hasSpace ? text.slice(space + 1) : ''
    return { text, name, arg, hasSpace, command: registry.get(name) || null }
  }

  function commandItems(query) {
    const q = String(query || '').toLowerCase()
    return list()
      .filter((command) => {
        const name = command.name.toLowerCase()
        return !q || name.startsWith(q) || name.includes(q)
      })
      .map((command) => ({
        label: command.name,
        desc: command.desc,
        value: command.name,
        kind: 'command',
        takesArg: command.takesArg,
      }))
  }

  function rootPlaceholder(ctx) {
    return ctx && typeof ctx.rootPlaceholder === 'string' ? ctx.rootPlaceholder : 'command'
  }

  function placeholder(line, ctx) {
    const parsed = parse(line)
    if (!parsed.hasSpace) return rootPlaceholder(ctx)
    if (!parsed.command) return rootPlaceholder(ctx)
    return parsed.command.placeholder(parsed.arg, ctx) || ''
  }

  function preview(line, ctx) {
    const parsed = parse(line)
    if (!parsed.hasSpace) return commandItems(parsed.name)
    if (!parsed.command || !parsed.command.preview) return null
    try {
      const rows = parsed.command.preview(parsed.arg, ctx)
      return Array.isArray(rows) ? rows : null
    } catch (_) {
      return null
    }
  }

  async function complete(line, ctx) {
    const parsed = parse(line)
    if (!parsed.hasSpace) {
      return { items: commandItems(parsed.name), placeholder: rootPlaceholder(ctx) }
    }
    if (!parsed.command) {
      return {
        items: [{ label: `! unknown command: ${parsed.name}`, desc: '', value: '', kind: 'error' }],
        placeholder: rootPlaceholder(ctx),
      }
    }
    let items = []
    if (parsed.command.complete) {
      try {
        const answer = await parsed.command.complete(parsed.arg, ctx)
        if (Array.isArray(answer)) items = answer
        else if (answer && Array.isArray(answer.items)) items = answer.items
      } catch (e) {
        items = [{ label: `! ${e && e.message ? e.message : String(e)}`, kind: 'error' }]
      }
    }
    return { items, placeholder: placeholder(line, ctx) }
  }

  function delay(line) {
    const parsed = parse(line)
    return parsed.command ? parsed.command.delay : 0
  }

  async function execute(line, item, ctx) {
    const parsed = parse(line)
    if (!parsed.command || !parsed.command.run) return false
    await parsed.command.run(parsed.arg, item || null, ctx)
    return true
  }

  globalThis.__skiff_commands = {
    define,
    undefine,
    get,
    list,
    parse,
    complete,
    preview,
    placeholder,
    delay,
    run: execute,
  }
})()
