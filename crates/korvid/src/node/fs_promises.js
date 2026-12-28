// node:fs/promises — promise wrappers around the node:fs host-backed subset.

import { promises } from "node:fs";

export const readFile = promises.readFile;
export const writeFile = promises.writeFile;
export const readdir = promises.readdir;
export const stat = promises.stat;
export const lstat = promises.lstat;
export const access = promises.access;

export default promises;
