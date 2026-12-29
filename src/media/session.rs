//! One WebRTC peer connection, driven by str0m over a single UDP socket.

use std::convert::Infallible;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use str0m::bwe::{Bitrate, BweKind};
use str0m::change::SdpOffer;
use str0m::format::Codec;
use str0m::media::{Frequency, MediaTime, Mid};
use str0m::net::{Protocol, Receive};
use str0m::rtp::Extension;
use str0m::stats::PeerStats;
use str0m::{Candidate, Event, IceConnectionState, Input, Output, Rtc, RtcConfig};
use tokio::net::UdpSocket;
use tokio::sync::mpsc::{self, Receiver};
use tokio::time::MissedTickBehavior;

use super::capture::{Capture, Subject};
use super::encoder::Encoder;
use super::network::{self, Network};
use super::pattern::Pattern;
use super::{Display, EncodedFrame, HostTime, Source};

/// Constrained Baseline is the one H.264 profile every WebRTC browser must decode.
const H264_CONSTRAINED_BASELINE: u32 = 0x42e01f;
/// Half a second. Older pictures are not worth sending.
const MAX_WAITING_FRAMES: usize = 30;

/// Before the first measurement. str0m probes for six times as much at once.
const FIRST_ESTIMATE: Bitrate = Bitrate::mbps(3);
/// More than the picture takes, so that a fast network is known to be fast and frames leave at once.
const WANTED: Bitrate = Bitrate::mbps(50);

/// How long the browser may keep a frame to even out the network. With 0 as the shortest, Chrome shows each
/// frame at once, and fewer of them where the page draws slowly.
const SHORTEST_WAIT: MediaTime = MediaTime::new(10, Frequency::MILLIS);
const LONGEST_WAIT: MediaTime = MediaTime::new(40, Frequency::MILLIS);

/// A picture that did not change for this long is sent again.
const STILL: Duration = Duration::from_millis(33);

/// Tokio's own sleep takes up to a millisecond even if the time has passed. str0m wants to be called
/// again at once after each paced packet, so that would allow only some 1000 packets a second.
async fn until(deadline: Instant) {
    if deadline > Instant::now() {
        tokio::time::sleep_until(deadline.into()).await;
    }
}

pub struct Session {
    rtc: Rtc,
    socket: UdpSocket,
    address: SocketAddr,
    source: Source,
    display: Option<Display>,
    encoder: Arc<Encoder>,
    network: Network,
    /// No frames until then, so that a queue in the network can empty.
    paused_until: Option<Instant>,
    frames: Receiver<EncodedFrame>,
    mid: Option<Mid>,
    /// Frames flow for as long as this is held.
    _producer: Option<Producer>,
}

#[expect(dead_code, reason = "held only so that dropping it stops the frames")]
enum Producer {
    Screen(Capture),
    TestPattern(Pattern),
}

impl Session {
    /// Accepts the browser's offer. Returns the SDP answer and a session to [`run`](Self::run).
    pub async fn accept(
        offer: &str,
        bind: IpAddr,
        source: Source,
        display: Option<Display>,
    ) -> Result<(String, Self)> {
        // Firefox, for one, has no H.264 until it has downloaded a plugin.
        ensure!(offer.contains("H264/90000"), "this browser does not offer H.264");
        let offer = SdpOffer::from_sdp_string(offer).context("bad SDP offer")?;
        let socket = UdpSocket::bind((bind, 0)).await.context("binding the media socket")?;
        let address = socket.local_addr()?;

        let mut config = RtcConfig::new()
            .set_crypto_provider(Arc::new(str0m::crypto::from_feature_flags()))
            .clear_codecs()
            // Without it, `playout_delay` below never leaves this Mac, and Chrome waits.
            .set_extension(5, Extension::PlayoutDelay)
            .enable_bwe(Some(FIRST_ESTIMATE))
            // The mean of 3 s would be too late.
            .set_bwe_smoothing(false)
            .set_stats_interval(Some(network::INTERVAL));
        config.codec_config().add_h264(108.into(), Some(109.into()), true, H264_CONSTRAINED_BASELINE);
        let mut rtc = config.build(Instant::now());
        rtc.bwe().set_bitrate(Bitrate::ZERO, WANTED);
        rtc.add_local_candidate(Candidate::host(address, "udp")?);
        let answer = rtc.sdp_api().accept_offer(offer)?.to_sdp_string();

        let (output, frames) = mpsc::channel(MAX_WAITING_FRAMES);
        let network = Network::new(FIRST_ESTIMATE.as_f64());
        let encoder = Arc::new(Encoder::new(output, network.bitrate()));
        let session = Self {
            rtc,
            socket,
            address,
            source,
            display,
            encoder,
            network,
            paused_until: None,
            frames,
            mid: None,
            _producer: None,
        };
        Ok((answer, session))
    }

    /// Streams until the picture is lost, and says why. Dropping the future stops the capture.
    /// Nothing leaves this Mac any more once `is_allowed` says no.
    pub async fn run(mut self, is_allowed: impl Fn() -> bool) -> Result<Infallible> {
        let mut packet = vec![0; 2000];
        let mut still = tokio::time::interval(STILL);
        still.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            // str0m requires a full drain after every single mutation.
            let deadline = loop {
                match self.rtc.poll_output()? {
                    Output::Timeout(at) => break at,
                    Output::Transmit(_) if !is_allowed() => bail!("the viewer was forgotten"),
                    Output::Transmit(t) => drop(self.socket.send_to(&t.contents, t.destination).await?),
                    Output::Event(event) => self.handle(event)?,
                }
            };
            tokio::select! {
                received = self.socket.recv_from(&mut packet) => {
                    let (len, source) = received?;
                    let Ok(contents) = packet[..len].try_into() else { continue };
                    let receive = Receive { proto: Protocol::Udp, source, destination: self.address, contents };
                    self.rtc.handle_input(Input::Receive(Instant::now(), receive))?;
                }
                frame = self.frames.recv() => {
                    self.send(frame.context("the Mac stopped capturing")?)?;
                    if self.frames.is_empty() && self.encoder.is_behind() {
                        self.refresh()?;
                    }
                }
                _ = until(self.paused_until.unwrap_or(deadline)), if self.paused_until.is_some() => {
                    self.paused_until = None;
                    let estimate = Bitrate::bps(self.network.restart() as u64);
                    self.rtc.bwe().reset(estimate);
                    self.rtc.bwe().set_bitrate(Bitrate::ZERO, estimate);
                    self.follow_network()?;
                    self.refresh()?;
                }
                _ = still.tick() => {
                    self.encoder.repeat(HostTime(HostTime::now().0 - STILL.as_micros() as u64))?;
                }
                _ = until(deadline) => {
                    self.rtc.handle_input(Input::Timeout(Instant::now()))?;
                }
            }
        }
    }

    fn handle(&mut self, event: Event) -> Result<()> {
        match event {
            Event::MediaAdded(media) => self.mid = Some(media.mid),
            Event::Connected => {
                self._producer = Some(match self.source {
                    Source::Screen => {
                        let subject = Subject::Display(self.display.map(|display| display.id));
                        // Up to ten seconds if macOS does not answer. Other tasks need this thread.
                        let start = || Capture::start(self.encoder.clone(), subject);
                        Producer::Screen(tokio::task::block_in_place(start)?)
                    }
                    Source::TestPattern => Producer::TestPattern(Pattern::start(self.encoder.clone(), None)),
                    #[cfg(debug_assertions)]
                    Source::PatternOn(_) => Producer::TestPattern(Pattern::start(self.encoder.clone(), None)),
                    #[cfg(debug_assertions)]
                    Source::BusyPattern(every) => {
                        Producer::TestPattern(Pattern::start(self.encoder.clone(), Some(every)))
                    }
                    #[cfg(debug_assertions)]
                    Source::WindowOf(process) => {
                        Producer::Screen(Capture::start(self.encoder.clone(), Subject::WindowOf(process))?)
                    }
                });
            }
            Event::KeyframeRequest(_) => self.refresh()?,
            Event::EgressBitrateEstimate(BweKind::Twcc { estimate, .. }) => {
                // str0m probes for twice what we want. On a slow network that has to stay a small burst.
                // The first event only repeats what we start from, before the first probe.
                if estimate != FIRST_ESTIMATE {
                    self.rtc.bwe().set_bitrate(Bitrate::ZERO, estimate.min(WANTED));
                }
                self.network.estimated(estimate.as_f64());
                self.follow_network()?;
            }
            Event::PeerStats(PeerStats { rtt: Some(trip), egress_loss_fraction, .. }) => {
                if let Some(pause) = self.network.measured(trip, egress_loss_fraction.unwrap_or(0.0)) {
                    self.encoder.hold();
                    self.forget_sent();
                    self.paused_until = Some(Instant::now() + pause);
                }
                self.follow_network()?;
            }
            Event::IceConnectionStateChange(IceConnectionState::Disconnected) => {
                bail!("the video connection was lost")
            }
            _ => {}
        }
        Ok(())
    }

    /// A pause ends with a keyframe anyway.
    fn refresh(&self) -> Result<()> {
        if self.paused_until.is_some() { Ok(()) } else { self.encoder.refresh() }
    }

    /// Nothing sent so far is worth a repair any more. The browser would still ask, for seconds.
    fn forget_sent(&mut self) {
        if let Some(mid) = self.mid
            && let Some(video) = self.rtc.direct_api().stream_tx_by_mid(mid, None)
        {
            // The same as str0m's own.
            video.set_rtx_cache(2000, Duration::from_secs(3), Some(0.15));
        }
    }

    fn follow_network(&mut self) -> Result<()> {
        if let Some(mid) = self.mid
            && let Some(video) = self.rtc.direct_api().stream_tx_by_mid(mid, None)
        {
            video.set_unpaced(!self.network.is_estimate_believed());
        }
        self.encoder.set_coarse(self.network.is_restarting());
        self.encoder.set_bitrate(self.network.bitrate())
    }

    fn send(&mut self, frame: EncodedFrame) -> Result<()> {
        let Some(writer) = self.mid.and_then(|mid| self.rtc.writer(mid)) else { return Ok(()) };
        let Some(pt) = writer.payload_params().find(|p| p.spec().codec == Codec::H264).map(|p| p.pt()) else {
            return Ok(());
        };
        // The RTP timestamp is the capture time itself, so the browser can compute the latency of
        // any frame from `requestVideoFrameCallback` without a side channel.
        let rtp_time = MediaTime::new(frame.captured_at.0 * 9 / 100, Frequency::NINETY_KHZ);
        writer.playout_delay(SHORTEST_WAIT, LONGEST_WAIT).write(pt, Instant::now(), rtp_time, frame.data)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::Host;
    use crate::media::HostTime;
    use std::net::Ipv4Addr;
    use str0m::media::{Direction, MediaKind};
    use tokio::time::timeout;

    const HOME: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

    /// A browser, as far as the video is concerned.
    struct Browser {
        rtc: Rtc,
        socket: UdpSocket,
    }

    impl Browser {
        /// The RTP time of the next frame.
        async fn frame(&mut self) -> u32 {
            let mut packet = vec![0; 2000];
            loop {
                let deadline = loop {
                    match self.rtc.poll_output().unwrap() {
                        Output::Timeout(at) => break at,
                        Output::Transmit(t) => {
                            // The other end may be gone.
                            let _ = self.socket.send_to(&t.contents, t.destination).await;
                        }
                        Output::Event(Event::MediaData(frame)) => return frame.time.numer() as u32,
                        Output::Event(_) => {}
                    }
                };
                tokio::select! {
                    received = self.socket.recv_from(&mut packet) => {
                        let Ok((len, source)) = received else { continue };
                        let Ok(contents) = packet[..len].try_into() else { continue };
                        let destination = self.socket.local_addr().unwrap();
                        let receive = Receive { proto: Protocol::Udp, source, destination, contents };
                        self.rtc.handle_input(Input::Receive(Instant::now(), receive)).unwrap();
                    }
                    _ = tokio::time::sleep_until(deadline.into()) => {
                        self.rtc.handle_input(Input::Timeout(Instant::now())).unwrap();
                    }
                }
            }
        }
    }

    /// Nobody here ends the video, as when the WebSocket's task is stuck.
    #[tokio::test]
    async fn a_frame_captured_after_the_revoke_is_not_sent() {
        let socket = UdpSocket::bind((HOME, 0)).await.unwrap();
        let mut config = RtcConfig::new()
            .set_crypto_provider(Arc::new(str0m::crypto::from_feature_flags()))
            .clear_codecs();
        config.codec_config().add_h264(108.into(), Some(109.into()), true, H264_CONSTRAINED_BASELINE);
        config.extension_map().set(5, Extension::PlayoutDelay);
        let mut rtc = config.build(Instant::now());
        rtc.add_local_candidate(Candidate::host(socket.local_addr().unwrap(), "udp").unwrap());
        let mut sdp = rtc.sdp_api();
        sdp.add_media(MediaKind::Video, Direction::RecvOnly, None, None, None);
        let (offer, pending) = sdp.apply().unwrap();
        let (answer, mut session) =
            Session::accept(&offer.to_sdp_string(), HOME, Source::TestPattern, None).await.unwrap();
        assert!(answer.contains("playout-delay"), "or the browser waits before it shows a frame");
        assert!(answer.contains("transport-cc"), "or nothing measures the network");
        let answer = str0m::change::SdpAnswer::from_sdp_string(&answer).unwrap();
        rtc.sdp_api().accept_answer(pending, answer).unwrap();
        let mut browser = Browser { rtc, socket };

        // Frames from here instead of the encoder, which needs hardware that CI may not have.
        let (camera, frames) = mpsc::channel(MAX_WAITING_FRAMES);
        session.frames = frames;
        tokio::spawn(async move {
            let data = [&[0, 0, 0, 1, 0x65][..], &[7; 5000]].concat();
            loop {
                let _ = camera.try_send(EncodedFrame { captured_at: HostTime::now(), data: data.clone() });
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        });

        let host = Arc::new(Host::for_test("video", None));
        let viewer = host.pair(&host.new_token().unwrap(), "iPhone", HOME).unwrap();
        let video = tokio::spawn(crate::viewer::stream(&host, viewer, session));
        for _ in 0..3 {
            timeout(Duration::from_secs(10), browser.frame()).await.expect("the video runs");
        }

        host.forget_all();
        let revoked_at = (HostTime::now().0 * 9 / 100) as u32;
        let watch = async {
            loop {
                let late = browser.frame().await.wrapping_sub(revoked_at) as i32;
                assert!(late <= 0, "a frame from {} ms after the revoke", late / 90);
            }
        };
        assert!(timeout(Duration::from_millis(500), watch).await.is_err());
        assert!(video.is_finished(), "and the capture has ended");
    }
}
