// node:fs/promises — promise wrappers around the node:fs host-backed subset.

import { promises } from "node:fs";

export const access = promises.access;
export const readFile = promises.readFile;
export const writeFile = promises.writeFile;
export const appendFile = promises.appendFile;
export const readdir = promises.readdir;
export const mkdir = promises.mkdir;
export const rm = promises.rm;
export const rmdir = promises.rmdir;
export const unlink = promises.unlink;
export const rename = promises.rename;
export const copyFile = promises.copyFile;
export const realpath = promises.realpath;
export const readlink = promises.readlink;
export const symlink = promises.symlink;
export const link = promises.link;
export const chmod = promises.chmod;
export const stat = promises.stat;
export const lstat = promises.lstat;

export default promises;
