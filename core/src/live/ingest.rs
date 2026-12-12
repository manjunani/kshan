//! UDP fan-out: the camera sends MPEG-TS to the Mac on port 8554; every packet is re-sent
//! to 127.0.0.1:<port> for each output, so each ffmpeg reads its own copy and Rust never
//! decodes the video.

use crate::error::{CamError, Result};
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

pub struct Ingest {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    port: u16,
    packets: Arc<AtomicU64>,
}

/// True for the addresses the camera stream may come from: this Mac (loopback, used by tests and
/// local tools) or the GoPro USB network (172.20.0.0 - 172.29.255.255). Packets from anywhere else
/// on the LAN are dropped, so other devices cannot inject video into the viewfinder or a live stream.
pub fn is_camera_source(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            let o = v4.octets();
            v4.is_loopback() || (o[0] == 172 && (20..=29).contains(&o[1]))
        }
        std::net::IpAddr::V6(v6) => v6.is_loopback(),
    }
}

impl Ingest {
    /// Binds 0.0.0.0:`listen_port` (0 picks a free port) and forwards packets from the camera
    /// (see [`is_camera_source`]) to `out_ports` on 127.0.0.1.
    pub fn start(listen_port: u16, out_ports: &[u16]) -> Result<Self> {
        let rx = UdpSocket::bind(("0.0.0.0", listen_port))
            .map_err(|e| CamError::Live { msg: format!("cannot listen on UDP {listen_port}: {e}") })?;
        rx.set_read_timeout(Some(Duration::from_millis(200)))?;
        let port = rx.local_addr()?.port();
        let tx = UdpSocket::bind(("127.0.0.1", 0))?;
        let targets: Vec<SocketAddr> =
            out_ports.iter().map(|p| SocketAddr::from(([127, 0, 0, 1], *p))).collect();
        let stop = Arc::new(AtomicBool::new(false));
        let packets = Arc::new(AtomicU64::new(0));
        let thread = {
            let stop = stop.clone();
            let packets = packets.clone();
            std::thread::Builder::new()
                .name("camhub-live-ingest".into())
                .spawn(move || {
                    let mut buf = vec![0u8; 65536];
                    while !stop.load(Ordering::SeqCst) {
                        match rx.recv_from(&mut buf) {
                            Ok((_, from)) if !is_camera_source(from.ip()) => continue,
                            Ok((n, _)) => {
                                packets.fetch_add(1, Ordering::Relaxed);
                                for t in &targets {
                                    // A missing reader (ffmpeg restarting) is fine: drop the packet.
                                    let _ = tx.send_to(&buf[..n], t);
                                }
                            }
                            Err(_) => continue, // timeout: check the stop flag
                        }
                    }
                })
                .map_err(|e| CamError::Live { msg: format!("ingest thread: {e}") })?
        };
        Ok(Self { stop, thread: Some(thread), port, packets })
    }

    /// The UDP port actually bound.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// Packets received from the camera so far.
    pub fn packets(&self) -> u64 {
        self.packets.load(Ordering::Relaxed)
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Ingest {
    fn drop(&mut self) {
        self.stop();
    }
}
