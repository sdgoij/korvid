import { Greeting } from "./component.jsx";
import { answer, doubled } from "./util";

interface AppState {
    readonly count: number;
}

export default function main(_app: unknown): void {
    const state: AppState = { count: doubled(answer()) };
    void state;
    void Greeting;
}
