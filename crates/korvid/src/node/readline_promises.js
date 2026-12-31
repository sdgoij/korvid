// node:readline/promises — the promise-oriented readline interface. The
// Interface class inherits the line events, async iterator and prompt helpers
// from node:readline; question() returns a promise when no callback is given.

import { Interface as BaseInterface, clearLine, clearScreenDown, cursorTo, moveCursor } from "node:readline";

export class Interface extends BaseInterface {
  question(query, options = undefined) {
    return super.question(query, options);
  }
}

export function createInterface(options, output = undefined) {
  if (options !== null && typeof options === "object" && typeof options.on !== "function") {
    return new Interface(options);
  }
  return new Interface({ input: options, output });
}

export default {
  Interface,
  clearLine,
  clearScreenDown,
  createInterface,
  cursorTo,
  moveCursor,
};
