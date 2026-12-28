import { Clock } from "./pure.js";

/**
 * Receives the Mac's screen into a <video>. Each frame shown raises a `frameshown` event on the
 * element with its age in milliseconds.
 */
export class ScreenVideo {
  #peer = new RTCPeerConnection();
  #element;
  #clock = new Clock();
  #closed = false;

  /**
   * @param {HTMLVideoElement} element
   * @param {(isLive: boolean) => void} onLiveChange a frozen picture looks just like a still screen
   * @param {() => void} onFirstFrame from here on this is what is on the page, and no picture before it
   */
  constructor(element, onLiveChange, onFirstFrame) {
    this.#element = element;
    this.#peer.onconnectionstatechange = () => {
      const state = this.#peer.connectionState;
      if (state === "connected") onLiveChange(true);
      if (state === "disconnected" || state === "failed") onLiveChange(false);
    };
    const { receiver } = this.#peer.addTransceiver("video", { direction: "recvonly" });
    // Show frames as they arrive. Smoothness matters less than being current.
    receiver.jitterBufferTarget = 0;
    this.#peer.ontrack = ({ track }) => {
      element.srcObject = new MediaStream([track]);
      // Not earlier, or the last frame of another picture could count as ours.
      element.addEventListener("loadeddata", () => this.#closed || onFirstFrame(), { once: true });
      element.requestVideoFrameCallback(this.#onFrame);
    };
  }

  async offer() {
    await this.#peer.setLocalDescription();
    return this.#peer.localDescription.sdp;
  }

  /** @param {string} sdp */
  accept(sdp) {
    return this.#peer.setRemoteDescription({ type: "answer", sdp });
  }

  /** @param {{sent: number, host_us: number}} pong */
  syncClock({ sent, host_us }) {
    this.#clock.sample(sent, host_us, performance.now());
  }

  close() {
    this.#closed = true;
    this.#peer.close();
  }

  #onFrame = (_, { expectedDisplayTime, rtpTimestamp }) => {
    if (this.#closed) return;
    this.#element.requestVideoFrameCallback(this.#onFrame);
    if (rtpTimestamp === undefined || !Number.isFinite(this.#clock.errorMs)) return;
    const detail = { ageMs: this.#clock.ageMs(expectedDisplayTime, rtpTimestamp), clockErrorMs: this.#clock.errorMs };
    this.#element.dispatchEvent(new CustomEvent("frameshown", { detail }));
  };
}
