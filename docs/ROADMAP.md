# Roadmap

What is missing, in the order we fix it. It comes from [comparing Wingseat with other apps](COMPETITORS.md) and from our own [scorecard](SCORECARD.md). There are no dates. A step is done when its check passes, not when the code is there.

One question decides the order: **does it help you answer the agent well when you are away from the desk?**

## 1. Reach the person

Today the promise breaks here. You have to look at the page to learn that something waits.

| Gap | Plan | Done when |
|---|---|---|
| A phone that comes back too late finds a denial | Built: the request [is held](DESIGN.md#holding-what-waits) for up to two minutes for the device that left, over Tailscale. [20 of 20](MEASUREMENTS.md#away-and-back-over-tailscale) with a frozen browser on another Mac. Still to do: try it on a real iPhone | On a real iPhone, a request asked before or after the lock can be answered on return within the two minutes, 20 of 20 |
| Nothing tells you that a request waits | Notify the phone. The notification only says that something waits: no command and no Allow button, because you must see the whole request | On a locked iPhone, 20 of 20 requests notify within 10 s, and opening one shows the live request. No action runs without an Allow, also when the notification is late, lost or opened twice |
| The Mac falls asleep | Built: it [stays awake](DESIGN.md#staying-awake) while an agent runs under Wingseat, and nothing is left after Stop, a crash or a normal end (`tests/awake.rs`). Still to do: watch it on a Mac that would otherwise have gone to sleep | An agent idle for longer than the sleep setting still reaches the phone |
| macOS does not know who made the build | Sign and notarize the release | A copy downloaded with a browser opens without a workaround |

**To decide first:** on an iPhone, web notifications need the page [on the Home Screen](https://webkit.org/blog/13878/web-push-for-web-apps-on-ios-and-ipados/) and go through Apple's servers. We also expect them to need HTTPS, which Tailscale can provide. This would be the first thing to leave your network, so it has to be off until you turn it on, and carry no details. If that cannot be built without weakening [the principles](STRATEGY.md#principles), we write down why and look for another way.

## 2. First use in three minutes

| Gap | Plan | Done when |
|---|---|---|
| You type a long link into the phone. TailRemote shows a QR code | Built: a [QR code](DESIGN.md#the-qr-code) below the link, which stays single use. Still to do: watch people use it, with a real phone | The first request is answered within 3 minutes of the install, in 4 of 5 tries by people who have not seen it |

## 3. Control that holds up on a real phone

| Gap | Plan | Done when |
|---|---|---|
| Nobody has measured the controls on a real iPhone | Run the five tasks in the [scorecard](SCORECARD.md), then fix what fails | Its bar: 9 of 10 right, within the time |
| The picture was a fixed 12 Mbit/s. TailRemote and RustDesk adapt | Built: it [follows the network's estimate](DESIGN.md#media). [Measured](MEASUREMENTS.md#a-slow-link) on a simulated link: 92 to 95 ms, p95, and rarely a pause of up to 0.8 s. On a real Wi-Fi it is as smooth as before. When the simulated link suddenly gets much slower, the picture is back [within a second or so](MEASUREMENTS.md#a-sudden-drop). Still to do: a real mobile network, and lost packets | On a 3 Mbit/s link with 80 ms delay, the picture keeps moving and a tap is acted on within 300 ms, p95 |
| Only the main display | Built: [choose a display](DESIGN.md#more-than-one-display) on the page. [Measured](MEASUREMENTS.md#several-displays) with virtual displays, one of them Retina. Still to do: real second monitors | Clicks land where they should on every display, Retina or not |

## 4. A stricter yes

This is where we want to stay ahead.

| Gap | Plan | Done when |
|---|---|---|
| An unlocked phone can approve | Face ID or a fingerprint for Allow, as an option | The host refuses an Allow without a fresh check by the paired phone, tested with a replayed one |
| Using the Mac's own mouse does not pause the agent | Built, as an [option](DESIGN.md#someone-at-the-mac): `--pause-on-local-input`. [Measured](MEASUREMENTS.md#someone-at-the-mac) with posted events and 14 real uses. Still to do: each kind of real input by itself | Held within 100 ms, p95, and Wingseat's own clicks never trigger it |

## When people ask for it

- More agents, if they have a hook that can refuse. Without one, the gate would be a promise we cannot keep.
- A Linux host.
- Unlocking the Mac from the phone. It needs a helper with more rights than the rest of Wingseat, so it needs a good reason.

## Left to the others

Sound, file transfer, virtual displays, 120 fps, gaming, a Windows host, a relay of our own. RustDesk, TailRemote and Jump Desktop do these well, and none of them helps you judge a request. Use them next to Wingseat.

An agent that uses the desktop through Wingseat is not planned either. Wingseat holds the agent back; it does not give it more to work with.
