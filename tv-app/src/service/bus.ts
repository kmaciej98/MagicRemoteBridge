// SPDX-License-Identifier: Apache-2.0

import Service from "webos-service";

export const SERVICE_ID = "io.github.kmaciej98.magicremotebridge.service";

type Payload = Record<string, unknown>;

const service = new Service(SERVICE_ID);

/** Calls a method of the TV. Rejects if the TV refuses. */
export function call(uri: string, parameters: object = {}): Promise<Payload> {
  return new Promise((resolve, reject) => {
    service.call(uri, parameters, ({ payload }) => {
      if (payload["returnValue"] === false) reject(new Error(`${uri}: ${String(payload["errorText"])}`));
      else resolve(payload);
    });
  });
}

/** Offers a method to the app. webOS keeps the service running until the method has finished. */
export function register(method: string, handler: (parameters: Payload) => Promise<void>): void {
  service.register(method, (message) => {
    handler(message.payload).then(
      () => message.respond({ returnValue: true }),
      (error: unknown) => message.respond({ returnValue: false, errorText: String(error) }),
    );
  });
}
