import type { Answer } from "./types";

export function answer(): Answer {
    return 42;
}

export function doubled(value: number): number {
    return value * 2;
}
