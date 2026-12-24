import type { Scope } from "./api.js";

export interface View {
  el: HTMLElement;
  /** true: `el` is already the panel's `.col` (the index surface owns its header + tree). */
  full?: boolean;
  destroy?: () => void;
}

export type Mount = (scope: Scope) => View;
