# Roadmap

What is missing, in the order we fix it. It comes from [comparing Wingseat with other apps](COMPETITORS.md) and from our own [scorecard](SCORECARD.md). There are no dates. A step is done when its check passes, not when the code is there.

One question decides the order: **does it help you answer the agent well when you are away from the desk?**

## 1. Reach the person

Today the promise breaks here. You have to keep the page open.

| Gap | Plan | Done when |
|---|---|---|
| A locked phone means a denial about 10 seconds later, and nothing tells you | Notify the phone and hold the request for a limited time, two minutes to begin with. Still no answer, still a no. The notification only says that something waits: no command and no Allow button, because you must see the whole request | On a locked iPhone, 20 of 20 requests notify within 10 s, and opening one shows the live request. No action runs without an Allow, also when the notification is late, lost or opened twice |
| The Mac falls asleep | Built: it [stays awake](DESIGN.md#staying-awake) while an agent runs under Wingseat, and nothing is left after Stop, a crash or a normal end (`tests/awake.rs`). Still to do: watch it on a Mac that would otherwise have gone to sleep | An agent idle for longer than the sleep setting still reaches the phone |
| macOS does not know who made the build | Sign and notarize the release | A copy downloaded with a browser opens without a workaround |

**To decide first:** on an iPhone, web notifications need the page [on the Home Screen](https://webkit.org/blog/13878/web-push-for-web-apps-on-ios-and-ipados/) and go through Apple's servers. We also expect them to need HTTPS, which Tailscale can provide. This would be the first thing to leave your network, so it has to be off until you turn it on, and carry no details. If that cannot be built without weakening [the principles](STRATEGY.md#principles), we write down why and look for another way.

## 2. First use in three minutes

| Gap | Plan | Done when |
|---|---|---|
| You type a long link into the phone. TailRemote shows a QR code | Show the pairing link as a QR code in the terminal. Anything that can read the terminal can still read it, so it stays single use | The first request is answered within 3 minutes of the install, in 4 of 5 tries by people who have not seen it |
| You look up the Mac's Tailscale address yourself | Find it, and offer it. Never listen on it without being told to | `wingseat doctor` prints the exact command to run |

## 3. Control that holds up on a real phone

| Gap | Plan | Done when |
|---|---|---|
| Nobody has measured the controls on a real iPhone | Run the five tasks in the [scorecard](SCORECARD.md), then fix what fails | Its bar: 9 of 10 right, within the time |
| The picture is a fixed 12 Mbit/s. TailRemote and RustDesk adapt | Follow the network's estimate, and lower the picture before input lags | On a 3 Mbit/s link with 80 ms delay, the picture keeps moving and a tap is acted on within 300 ms, p95 |
| Only the main display | Choose a display from the phone | Clicks land where they should on every display, Retina or not |

## 4. A stricter yes

This is where we want to stay ahead.

| Gap | Plan | Done when |
|---|---|---|
| An unlocked phone can approve | Face ID or a fingerprint for Allow, as an option | The host refuses an Allow without a fresh check by the paired phone, tested with a replayed one |
| Using the Mac's own mouse does not pause the agent | Pause on local input, as freefall and DeskDive do | Held within 100 ms, p95, and Wingseat's own clicks never trigger it |

## When people ask for it

- More agents, if they have a hook that can refuse. Without one, the gate would be a promise we cannot keep.
- A Linux host.
- Unlocking the Mac from the phone. It needs a helper with more rights than the rest of Wingseat, so it needs a good reason.

## Left to the others

Sound, file transfer, virtual displays, 120 fps, gaming, a Windows host, a relay of our own. RustDesk, TailRemote and Jump Desktop do these well, and none of them helps you judge a request. Use them next to Wingseat.

An agent that uses the desktop through Wingseat is not planned either. Wingseat holds the agent back; it does not give it more to work with.
