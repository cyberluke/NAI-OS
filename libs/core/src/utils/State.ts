import { invoke as tauriInvoke } from "@tauri-apps/api/core";
import { listen as tauriListen, type Options as ListenerOptions } from "@tauri-apps/api/event";

import type {
  AllSeelenCommandArguments,
  AllSeelenEventPayloads,
  SeelenCommand,
  SeelenEvent,
  UnSubscriber,
} from "../handlers/mod.ts";

// deno-lint-ignore no-explicit-any
interface ConstructorWithSingleArg<T = any> {
  // deno-lint-ignore no-explicit-any
  new (arg0: T): any;
}

export async function newFromInvoke<
  Command extends SeelenCommand,
  This extends ConstructorWithSingleArg,
>(
  Class: This,
  command: Command,
  args?: NonNullable<AllSeelenCommandArguments[Command]>,
): Promise<InstanceType<This>> {
  // The inferred argument/return unions of every command
  // (`AllSeelenCommandArguments`/`AllSeelenCommandReturns`) exceed TS's
  // complexity heuristic once the command list grows past a few hundred
  // entries (TS2590). The constructor arg is already `any` by the
  // `ConstructorWithSingleArg` default, so resolving the invoke through `any`
  // loses nothing and keeps the wrapper usable for every command.
  // deno-lint-ignore no-explicit-any
  const raw: any = await tauriInvoke(command as any, args as any);
  return new Class(raw);
}

export function newOnEvent<
  Event extends SeelenEvent,
  This extends ConstructorWithSingleArg<AllSeelenEventPayloads[Event]>,
>(
  cb: (instance: InstanceType<This>) => void,
  Class: This,
  event: Event,
  options?: ListenerOptions,
): Promise<UnSubscriber> {
  return tauriListen(
    event,
    (eventData) => {
      cb(new Class(eventData.payload as AllSeelenEventPayloads[Event]));
    },
    options,
  );
}
