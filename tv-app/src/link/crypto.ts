// SPDX-License-Identifier: Apache-2.0

// Key agreement and encryption. See docs/protocol.md, which has to change together with this file.

/** 2: moves carry the time when they were measured, and the PC reports its display. */
const VERSION = 2;
const MAGIC = [0x4d, 0x52, 0x42]; // "MRB"
const KEY_ID_LABEL = "MagicRemoteBridge v1 key id";
const KEYS_LABEL = "MagicRemoteBridge v2 keys";
/** An uncompressed P-256 point. */
const POINT = 65;
/** Far more than a connection ever needs, and far below what AES-GCM allows with one key. */
const MAX_MESSAGES = 2 ** 32;

const CURVE = { name: "ECDH", namedCurve: "P-256" };

export type Bytes = Uint8Array<ArrayBuffer>;

export interface SessionKeys {
  /** For what the TV sends. */
  client: Cipher;
  /** For what the PC sends. */
  server: Cipher;
}

export interface ClientHandshake {
  hello: Bytes;
  /** Derives the keys from the answer of the PC. */
  finish(serverHello: Bytes): Promise<SessionKeys>;
}

export async function startHandshake(pairingKey: Bytes): Promise<ClientHandshake> {
  const [id, pair] = await Promise.all([
    keyId(pairingKey),
    crypto.subtle.generateKey(CURVE, false, ["deriveBits"]) as Promise<CryptoKeyPair>,
  ]);
  const point = new Uint8Array(await crypto.subtle.exportKey("raw", pair.publicKey));
  const hello = concat([...MAGIC, VERSION], id, point);

  return {
    hello,
    async finish(serverHello) {
      const start = serverHello.subarray(0, 4);
      if (serverHello.length !== 4 + POINT || [...MAGIC, VERSION].some((byte, i) => start[i] !== byte)) {
        throw new Error("the answer is not a hello");
      }
      // Fails if it is not a point on the curve.
      const serverPoint = await crypto.subtle.importKey("raw", serverHello.slice(4), CURVE, false, []);
      const shared = await crypto.subtle.deriveBits({ name: "ECDH", public: serverPoint }, pair.privateKey, 256);
      const secret = await crypto.subtle.importKey("raw", shared, "HKDF", false, ["deriveBits"]);
      const info = concat(ascii(KEYS_LABEL), hello, serverHello);
      const keys = await crypto.subtle.deriveBits({ name: "HKDF", hash: "SHA-256", salt: pairingKey, info }, secret, 512);
      const [client, server] = await Promise.all([Cipher.create(keys.slice(0, 32)), Cipher.create(keys.slice(32))]);
      return { client, server };
    },
  };
}

async function keyId(pairingKey: Bytes): Promise<Uint8Array> {
  const key = await crypto.subtle.importKey("raw", pairingKey, { name: "HMAC", hash: "SHA-256" }, false, ["sign"]);
  return new Uint8Array(await crypto.subtle.sign("HMAC", key, ascii(KEY_ID_LABEL)), 0, 8);
}

/**
 * Encrypts or decrypts the messages of one direction. The nonce is a counter that is not transmitted: a message that is
 * missing, repeated or out of order does not decrypt. It is taken when the method is called, so calls may overlap.
 */
export class Cipher {
  private count = 0;
  private readonly key: CryptoKey;

  private constructor(key: CryptoKey) {
    this.key = key;
  }

  static async create(key: ArrayBuffer): Promise<Cipher> {
    return new Cipher(await crypto.subtle.importKey("raw", key, "AES-GCM", false, ["encrypt", "decrypt"]));
  }

  async seal(block: Uint8Array): Promise<Bytes> {
    return new Uint8Array(await crypto.subtle.encrypt(this.nextParameters(), this.key, block as Bytes));
  }

  async open(sealed: Bytes): Promise<Bytes> {
    return new Uint8Array(await crypto.subtle.decrypt(this.nextParameters(), this.key, sealed));
  }

  private nextParameters(): AesGcmParams {
    if (this.count === MAX_MESSAGES) throw new Error("the connection has used up its keys");
    const iv = new Uint8Array(12);
    new DataView(iv.buffer).setUint32(8, this.count);
    this.count += 1;
    return { name: "AES-GCM", iv };
  }
}

function ascii(text: string): Bytes {
  return Uint8Array.from(text, (char) => char.charCodeAt(0));
}

function concat(...parts: ArrayLike<number>[]): Bytes {
  const result = new Uint8Array(parts.reduce((length, part) => length + part.length, 0));
  let position = 0;
  for (const part of parts) {
    result.set(part, position);
    position += part.length;
  }
  return result;
}
