// SPDX-License-Identifier: Apache-2.0

/** The part of the library that this app uses. Every TV has it, https://webostv.developer.lge.com/develop/references/webos-service-reference */
declare module "webos-service" {
  namespace Service {
    interface Message {
      payload: Record<string, unknown>;
      respond(reply: object): void;
    }
  }
  class Service {
    constructor(id: string);
    register(method: string, handler: (message: Service.Message) => void): void;
    call(uri: string, parameters: object, callback: (reply: Service.Message) => void): void;
  }
  export default Service;
}
