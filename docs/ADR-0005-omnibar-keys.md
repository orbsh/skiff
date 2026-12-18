# ADR: the omnibar is `o`

Date: 2026-12-14  Status: **Accepted** — amended 2026-12-16: `a` is the index toggle and `q`/`Q` are the omnibar's second pair of names (swapped with the index key); the reasoning below is the naming decision for `o`/`O` and applies to whichever pair carries it.

## The question

Two verbs need a key each: *open a name I type* and *open that name as another window*. mudra bound them
to `a` and `A`, with `o` and `O` as aliases. Why does skiff name them `o` and `O`?

## Context

mudra's keymap was laid out as clusters: `esdf` moves, `hjkl` moves by lines, and the rest of the alphabet
sits around that so one hand can reach it. In that layout `a` is a natural neighbour — home row, left hand,
next to the movement cluster — which is why it won.

skiff's keys divide differently. Hints (`s`/`S`) are a *look* verb: you point at something already drawn
on the page. Open/new is a *say* verb: it summons an input and waits for a name.

## Decision

`o` opens the omnibar in place, `O` opens it aimed at a new tab of this window, and `Alt+o` at a
sidecar window of its own — the digit prefix on `s` (`Ns`) is the hint's spelling for a chosen window
instance (ADR-0011). `s`/`S` keep the hints. `q`/`Q` are the omnibar's other two names, in place and in a new tab: they were left unbound at first and came back with the rest of mudra's table, because a key that did something in mudra and nothing here reads as a broken keyboard. (`a`/`A` were that pair for a day; the `q`/`a` swap of 2026-12-16 moved `a` to the index toggle and `Alt+a` to the console's surface menu, and `q`/`Q` took the second pair's place.)

The omnibar is the component: one field that takes an address, a search, and (next) `:verb` commands.

## Why

**A one-handed key buys nothing when the action ends in typing.** The whole argument for the `esdf`
cluster is that a hand already resting there can act without leaving the keyboard's shape. Open/new
breaks that premise: it always ends with a name typed into a field, so both hands are on the keyboard
before the action can complete. The cheap key is being spent on a step that is going to cost a sentence
anyway.

**`o` names the verb.** The two families then read the same way — `s`hint and `o`pen are verbs, `S` and `O` are those verbs aimed elsewhere in this window, `Alt+s`/`Alt+o` at a window of their own. A reader learns one rule (plain = here, shift = a new tab, alt = a new window) and gets the destinations without a mode. `a` reads as *address*: it names the field, not the action, and the field is not only an address bar — it searches, and it will take commands.

**Aliases are not free, until the rest of the table is not either.** mudra carried `o`/`O` as aliases of `a`/`A`, which meant two keys for one verb and a keymap where the same letter meant different things in different generations of muscle memory; keeping one mnemonic pair beside a single alias pair leaves no ambiguity to resolve at the keyboard. What changed is the company these keys keep: skiff binds most of the alphabet now, so the spare pair is not held in reserve but a dead one, and the ambiguity two names create is smaller than the silence a dead key gives back.

## Consequences

- `q`/`Q` are names, not a mechanism: one session call, four keys for the omnibar. `a` is the index toggle and `Alt+a` the console's surface menu, so a one-handed action that wanted `a` has to arrive as a different verb, because the name is taken.
- The destinations (hint/omnibar × here / new tab / new window) share one shape, so the background forms extend the same rule rather than adding keys — `Alt+Shift` is where they go.
- A reader coming from mudra keeps the keys they used, which is the point of porting the whole table rather than the tidy part of it.
