import { Patience } from "./pure.js";

const PING_MS = 1000;
const RETRY_MS = 1000;
const STORED = "wingseat-return";

/**
 * The WebSocket to the host, reopened after every interruption if the host gave us a way back.
 * That secret stays in this object, or in the tab's storage only if the host says so.
 */
export class Connection {
  #socket;
  #token;
  #secret;
  #alive;
  #on;

  /**
   * @param {string} token from the link, or empty
   * @param {{open(): void, message(message: object): void, lost(isBusy: boolean): void, over(why: string): void}} on
   */
  constructor(token, on) {
    this.#token = token;
    this.#secret = token ? null : sessionStorage.getItem(STORED);
    this.#on = on;
    setInterval(() => this.#tick(), PING_MS);
  }

  open() {
    if (!this.#token && !this.#secret) return this.#finish("unknown");
    const socket = new WebSocket(`ws://${location.host}/ws`);
    this.#socket = socket;
    this.#alive = new Patience(performance.now());
    socket.onopen = () => {
      this.send(this.#token ? "pair" : "return", this.#token ? { token: this.#token } : { secret: this.#secret });
      // It works once. If the answer gets lost, so is the link.
      this.#token = "";
    };
    socket.onmessage = ({ data }) => this.#receive(JSON.parse(data));
    socket.onclose = () => this.#lost();
  }

  send(type, fields) {
    if (this.#socket?.readyState === WebSocket.OPEN) this.#socket.send(JSON.stringify({ type, ...fields }));
  }

  ping = () => this.send("ping", { sent: performance.now() });

  /** No more attempts. */
  close() {
    this.#drop();
    this.#secret = null;
    sessionStorage.removeItem(STORED);
  }

  #receive(message) {
    this.#alive.heard(performance.now());
    if (message.type === "welcome") {
      this.#secret = message.secret;
      if (message.keep === "across_reloads") sessionStorage.setItem(STORED, message.secret);
      this.#on.message(message);
      this.#on.open();
    } else if (message.type === "refused" && message.busy) {
      this.#lost(true);
    } else if (message.type === "refused") {
      this.#finish("unknown");
    } else if (message.type === "replaced") {
      // The other tab has the same secret and needs it. Leave the storage alone.
      this.#drop();
      this.#secret = null;
      this.#on.over("replaced");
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

  #drop() {
    if (!this.#socket) return;
    this.#socket.onopen = this.#socket.onmessage = this.#socket.onclose = null;
    this.#socket.close();
    this.#socket = null;
  }
}
