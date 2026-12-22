import { Patience } from "./pure.js";

const PING_MS = 1000;
const RETRY_MS = 1000;

/**
 * The WebSocket to the host, reopened after every interruption if the host gave us a way back.
 * That secret stays in this object: browsers write everything they store to files.
 */
export class Connection {
  #socket;
  #token;
  #secret;
  #isSeated;
  #alive;
  #on;

  /**
   * @param {string} token from the link, or empty
   * @param {{open(): void, message(message: object): void, lost(isBusy: boolean): void, over(why: string): void}} on
   */
  constructor(token, on) {
    this.#token = token;
    this.#on = on;
    setInterval(() => this.#tick(), PING_MS);
  }

  open() {
    if (!this.#token && !this.#secret) return this.#finish("unknown");
    this.#socket = new WebSocket(`ws://${location.host}/ws`);
    this.#isSeated = false;
    this.#alive = new Patience(performance.now());
    this.#socket.onmessage = ({ data }) => this.#receive(JSON.parse(data));
    this.#socket.onclose = () => this.#lost();
  }

  send(type, fields) {
    if (this.#isSeated) this.#say(type, fields);
  }

  ping = () => this.send("ping", { sent: performance.now() });

  /** No more attempts. */
  close() {
    this.#drop();
    this.#token = this.#secret = null;
  }

  /** Waits for the host's word, because on a connection others can read the secret must not be sent. */
  #introduce(canReturn) {
    if (!canReturn) this.#secret = null;
    if (this.#token) this.#say("pair", { token: this.#token });
    else if (this.#secret) this.#say("return", { secret: this.#secret });
    else this.#finish("unknown");
    // It works once. If the answer gets lost, so is the link.
    this.#token = null;
  }

  #receive(message) {
    this.#alive.heard(performance.now());
    if (message.type === "hello") {
      this.#introduce(message.can_return);
    } else if (message.type === "welcome") {
      this.#secret = message.secret;
      this.#isSeated = true;
      this.#on.message(message);
      this.#on.open();
    } else if (message.type === "refused" && message.busy) {
      this.#lost(true);
    } else if (message.type === "refused") {
      this.#finish("unknown");
    } else if (message.type === "replaced") {
      this.#finish("replaced");
    } else {
      this.#on.message(message);
    }
  }

  #tick() {
    if (!this.#socket) return;
    this.ping();
    if (!this.#alive.lasts(performance.now())) this.#lost();
  }

  #lost(busy = false) {
    this.#drop();
    if (!this.#secret) return this.#finish("unknown");
    this.#on.lost(busy);
    setTimeout(() => this.#socket ?? (this.#secret && this.open()), RETRY_MS);
  }

  #finish(why) {
    this.close();
    this.#on.over(why);
  }

  #say(type, fields) {
    this.#socket.send(JSON.stringify({ type, ...fields }));
  }

  #drop() {
    if (!this.#socket) return;
    this.#socket.onmessage = this.#socket.onclose = null;
    this.#socket.close();
    this.#socket = null;
    this.#isSeated = false;
  }
}
