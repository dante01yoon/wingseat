import { Patience } from "./pure.js";

const STORED = "wingseat-way-back";

const PING_MS = 1000;
const RETRY_MS = 1000;

/**
 * The WebSocket to the host, reopened after every interruption if the host gave us a way back.
 * The host also says where that secret may be: nowhere, in this object, or in the tab, where it
 * survives a reload.
 */
export class Connection {
  #socket;
  #token;
  #secret;
  /** @type {"none" | "page" | "tab" | "blocked" | undefined} blocked: this browser stores nothing */
  #wayBack;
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
    try {
      this.#secret = sessionStorage.getItem(STORED);
    } catch {}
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

  get wayBack() {
    return this.#wayBack;
  }

  /** No more attempts. */
  close() {
    this.#drop();
    this.#token = null;
    this.#keep(null);
  }

  /** Whatever the tab stored before is replaced or gone. */
  #keep(secret) {
    this.#secret = secret;
    try {
      sessionStorage.removeItem(STORED);
      if (secret && this.#wayBack === "tab") sessionStorage.setItem(STORED, secret);
    } catch {
      this.#wayBack = "blocked";
    }
  }

  /** Waits for the host's word, because on a connection others can read the secret must not be sent. */
  #introduce(wayBack) {
    this.#wayBack = wayBack;
    // Also takes it out of the tab if it may not be there any more, whatever the host answers next.
    this.#keep(wayBack === "page" || wayBack === "tab" ? this.#secret : null);
    if (this.#token) this.#say("pair", { token: this.#token });
    else if (this.#secret) this.#say("return", { secret: this.#secret });
    else this.#finish("unknown");
    // It works once. If the answer gets lost, so is the link.
    this.#token = null;
  }

  #receive(message) {
    this.#alive.heard(performance.now());
    if (message.type === "hello") {
      this.#introduce(message.way_back);
    } else if (message.type === "welcome") {
      // Before anything is sent: our first ping tells the host that the old one is spent.
      this.#keep(message.secret);
      this.#isSeated = true;
      this.#on.message(message);
      this.#on.open();
    } else if (message.type === "refused" && message.busy) {
      this.#lost(true);
    } else if (message.type === "refused") {
      this.#finish("unknown");
    } else if (message.type === "replaced") {
      // The secret stays. If the other tab never gets the next one, this tab can still return with it.
      this.#drop();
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
