# ADR: the omnibar is `o`, and `a` stays free

Date: 2026-12-14  Status: **Accepted**

## The question

Two verbs need a key each: *open a name I type* and *open that name as another window*. mudra bound them
to `a` and `A`, with `o` and `O` as aliases. skiff binds `o` and `O`, and leaves `a`/`A` unbound. Why
move a key that muscle memory already knows?

## Context

mudra's keymap was laid out as clusters: `esdf` moves, `hjkl` moves by lines, and the rest of the alphabet
sits around that so one hand can reach it. In that layout `a` is a natural neighbour — home row, left hand,
next to the movement cluster — which is why it won.

skiff's keys divide differently. Hints (`s`/`S`) are a *look* verb: you point at something already drawn
on the page. Open/new is a *say* verb: it summons an input and waits for a name.

## Decision

`o` opens the omnibar in place, `O` opens it aimed at a new window — with `Alt+o` and `Alt+s` as the
second spelling of "new window" for a compositor that owns the bare shift forms. `s`/`S` keep the hints.
`a` and `A` are left unbound.

The omnibar is the component: one field that takes an address, a search, and (next) `:verb` commands.

## Why

**A one-handed key buys nothing when the action ends in typing.** The whole argument for the `esdf`
cluster is that a hand already resting there can act without leaving the keyboard's shape. Open/new
breaks that premise: it always ends with a name typed into a field, so both hands are on the keyboard
before the action can complete. The cheap key is being spent on a step that is going to cost a sentence
anyway.

**`o` names the verb.** The two families then read the same way — `s`hint and `o`pen are verbs, `S` and `O`
are those verbs aimed at another window. A reader learns one rule (plain = here, shift = elsewhere) and
gets four destinations. `a` reads as *address*: it names the field, not the action, and the field is not
only an address bar — it searches, and it will take commands.

**Aliases are not free.** mudra carried `o`/`O` as aliases of `a`/`A`, which meant two keys for one verb
and a keymap where the same letter meant different things in different generations of muscle memory.
Keeping only the mnemonic pair leaves no ambiguity to resolve at the keyboard.

## Consequences

- `a`/`A` stay free for an action that *is* one-handed, instead of being a second name for a typed one.
- The four destinations (hint/omnibar × here/new) share one shape, so the next two (a tab in the
  integrated window, a background tab) extend the same rule rather than adding keys.
- A reader coming from mudra loses a key they used; the ADR says so on purpose rather than quietly
  keeping both.
