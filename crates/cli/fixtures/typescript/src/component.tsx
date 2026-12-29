export interface Props {
    readonly name: string;
}

export function Greeting({ name }: Props) {
    return <div className="greeting">Hello {name}</div>;
}
