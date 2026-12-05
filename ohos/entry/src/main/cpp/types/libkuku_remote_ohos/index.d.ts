export const invoke: (cmd: string, argsJson: string) => Promise<string>;
export const onEvent: (listener: ((eventName: string, payloadJson: string) => void) | null) => void;
