//! One WebRTC peer connection, driven by str0m over a single UDP socket.

use std::convert::Infallible;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Instant;

use anyhow::{Context, Result, bail, ensure};
use str0m::change::SdpOffer;
use str0m::format::Codec;
use str0m::media::{Frequency, MediaTime, Mid};
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Event, IceConnectionState, Input, Output, Rtc, RtcConfig};
use tokio::net::UdpSocket;
use tokio::sync::mpsc::{self, Receiver};

use super::capture::Capture;
use super::encoder::Encoder;
use super::pattern::Pattern;
use super::{EncodedFrame, Source};

/// Constrained Baseline is the one H.264 profile every WebRTC browser must decode.
const H264_CONSTRAINED_BASELINE: u32 = 0x42e01f;
/// Half a second. Older pictures are not worth sending.
const MAX_WAITING_FRAMES: usize = 30;

pub struct Session {
    rtc: Rtc,
    socket: UdpSocket,
    address: SocketAddr,
    source: Source,
    encoder: Arc<Encoder>,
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
    pub async fn accept(offer: &str, bind: IpAddr, source: Source) -> Result<(String, Self)> {
        // Firefox, for one, has no H.264 until it has downloaded a plugin.
        ensure!(offer.contains("H264/90000"), "this browser does not offer H.264");
        let offer = SdpOffer::from_sdp_string(offer).context("bad SDP offer")?;
        let socket = UdpSocket::bind((bind, 0)).await.context("binding the media socket")?;
        let address = socket.local_addr()?;

        let mut config = RtcConfig::new()
            .set_crypto_provider(Arc::new(str0m::crypto::from_feature_flags()))
            .clear_codecs();
        config.codec_config().add_h264(108.into(), Some(109.into()), true, H264_CONSTRAINED_BASELINE);
        let mut rtc = config.build(Instant::now());
        rtc.add_local_candidate(Candidate::host(address, "udp")?);
        let answer = rtc.sdp_api().accept_offer(offer)?.to_sdp_string();

        let (output, frames) = mpsc::channel(MAX_WAITING_FRAMES);
        let encoder = Arc::new(Encoder::new(output));
        let session = Self { rtc, socket, address, source, encoder, frames, mid: None, _producer: None };
        Ok((answer, session))
    }

    /// Streams until the picture is lost, and says why. Dropping the future stops the capture.
    pub async fn run(mut self) -> Result<Infallible> {
        let mut packet = vec![0; 2000];
        loop {
            // str0m requires a full drain after every single mutation.
            let deadline = loop {
                match self.rtc.poll_output()? {
                    Output::Timeout(at) => break at,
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
                        self.encoder.refresh()?;
                    }
                }
                _ = tokio::time::sleep_until(deadline.into()) => {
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
                    Source::Screen => Producer::Screen(Capture::start(self.encoder.clone())?),
                    Source::TestPattern => Producer::TestPattern(Pattern::start(self.encoder.clone())),
                });
            }
            Event::KeyframeRequest(_) => self.encoder.refresh()?,
            Event::IceConnectionStateChange(IceConnectionState::Disconnected) => {
                bail!("the video connection was lost")
            }
            _ => {}
        }
        Ok(())
    }

    fn send(&mut self, frame: EncodedFrame) -> Result<()> {
        let Some(writer) = self.mid.and_then(|mid| self.rtc.writer(mid)) else { return Ok(()) };
        let Some(pt) = writer.payload_params().find(|p| p.spec().codec == Codec::H264).map(|p| p.pt()) else {
            return Ok(());
        };
        // The RTP timestamp is the capture time itself, so the browser can compute the latency of
        // any frame from `requestVideoFrameCallback` without a side channel.
        let rtp_time = MediaTime::new(frame.captured_at.0 * 9 / 100, Frequency::NINETY_KHZ);
        let no_buffering = MediaTime::ZERO;
        writer.playout_delay(no_buffering, no_buffering).write(pt, Instant::now(), rtp_time, frame.data)?;
        Ok(())
    }
}
