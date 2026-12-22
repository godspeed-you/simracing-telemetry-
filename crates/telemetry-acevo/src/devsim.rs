//! SYNTHETIC stand-in for the running game (development, tests, CI smoke).
//!
//! A thread runs the [`crate::synth::SynthGame`] producer in real time and
//! publishes its three regions: as Windows named mappings under a
//! non-game name prefix, or as in-process regions elsewhere. A script can
//! delay the start, pause, exit and restart the "game", which exercises
//! the waiting, stale, disconnected and reconnect paths of the live source
//! without the simulator. Everything it produces is marked synthetic.

use crate::acquire::RegionProvider;
use crate::synth::{GRAPHICS_SIZE, PHYSICS_SIZE, STATIC_SIZE, SynthConfig, SynthGame};
use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const NAMES: [&str; 3] = ["physics", "graphics", "static"];
const SIZES: [usize; 3] = [PHYSICS_SIZE, GRAPHICS_SIZE, STATIC_SIZE];

/// Timeline of the synthetic game, seconds from the start of the script.
#[derive(Clone, Debug, PartialEq)]
pub struct Script {
    /// The game starts (mappings appear).
    pub start_s: f64,
    /// Physics stops updating in `[from, to)`.
    pub pause_s: Option<(f64, f64)>,
    /// The game exits (mappings are released).
    pub exit_s: Option<f64>,
    /// The game starts again after an exit.
    pub restart_s: Option<f64>,
    /// Game build string written into the static region.
    pub build: String,
}

impl Default for Script {
    fn default() -> Self {
        Script {
            start_s: 0.0,
            pause_s: None,
            exit_s: None,
            restart_s: None,
            build: SynthConfig::default().build,
        }
    }
}

impl Script {
    /// `start=2,pause=6-8,exit=12,restart=15,build=0.11.0` (all optional).
    pub fn parse(s: &str) -> Result<Script, String> {
        let mut sc = Script::default();
        let num = |v: &str| {
            v.parse::<f64>()
                .ok()
                .filter(|x| x.is_finite() && (0.0..=86_400.0).contains(x))
                .ok_or_else(|| format!("invalid time {v:?}"))
        };
        for part in s.split(',').map(str::trim).filter(|p| !p.is_empty()) {
            let (k, v) = part
                .split_once('=')
                .ok_or_else(|| format!("expected key=value, got {part:?}"))?;
            match k {
                "start" => sc.start_s = num(v)?,
                "exit" => sc.exit_s = Some(num(v)?),
                "restart" => sc.restart_s = Some(num(v)?),
                "pause" => {
                    let (a, b) = v
                        .split_once('-')
                        .ok_or_else(|| format!("pause needs FROM-TO, got {v:?}"))?;
                    sc.pause_s = Some((num(a)?, num(b)?));
                }
                "build" => {
                    if v.is_empty() || v.len() > 14 || !v.bytes().all(|b| b.is_ascii_graphic()) {
                        return Err(format!("invalid build {v:?}"));
                    }
                    sc.build = v.to_string();
                }
                _ => return Err(format!("unknown key {k:?}")),
            }
        }
        Ok(sc)
    }

    /// Whether the game runs at `t` seconds.
    fn running(&self, t: f64) -> bool {
        if t < self.start_s {
            return false;
        }
        match (self.exit_s, self.restart_s) {
            (Some(e), Some(r)) => t < e || t >= r,
            (Some(e), None) => t < e,
            _ => true,
        }
    }
}

/// Where the producer publishes a region.
trait Published: Send {
    fn write(&self, data: &[u8]);
}

/// A running game: producer, its published regions, start time (s).
type Running = (SynthGame, Vec<Box<dyn Published>>, f64);

#[cfg(not(windows))]
mod backend {
    use super::*;
    use crate::region::{MemRegion, RegionSource};
    use std::sync::Mutex;

    /// In-process "named mappings": present while the game runs or a
    /// reader holds one open.
    #[derive(Default)]
    pub struct Names(pub Mutex<Vec<(String, MemRegion)>>);

    pub struct Pub {
        pub region: MemRegion,
    }

    impl Published for Pub {
        fn write(&self, data: &[u8]) {
            self.region.write(|d| d.copy_from_slice(data));
        }
    }

    pub struct Provider(pub Arc<Names>);

    impl RegionProvider for Provider {
        fn open(&mut self, name: &str) -> io::Result<Box<dyn RegionSource>> {
            let g = self.0.0.lock().unwrap_or_else(|e| e.into_inner());
            g.iter()
                .find(|(n, _)| n == name)
                .map(|(_, r)| Box::new(r.clone()) as Box<dyn RegionSource>)
                .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
        }
    }

    pub fn create(names: &Arc<Names>, name: &str, size: usize) -> io::Result<Box<dyn Published>> {
        let region = MemRegion::new(size);
        names
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((name.to_string(), region.clone()));
        Ok(Box::new(Pub { region }))
    }

    pub fn release(names: &Arc<Names>) {
        names.0.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }
}

#[cfg(windows)]
mod backend {
    use super::*;
    use crate::windows::test_support::OwnedMapping;

    /// Windows keeps the names itself; nothing to track.
    #[derive(Default)]
    pub struct Names(());

    impl Published for OwnedMapping {
        fn write(&self, data: &[u8]) {
            OwnedMapping::write(self, 0, data);
        }
    }

    pub type Provider = crate::windows::NamedMappingProvider;

    pub fn create(_: &Arc<Names>, name: &str, size: usize) -> io::Result<Box<dyn Published>> {
        Ok(Box::new(OwnedMapping::create(name, size)?))
    }

    /// Dropping the producer's mappings releases the names (once no
    /// reader holds them).
    pub fn release(_: &Arc<Names>) {}
}

/// The running synthetic game.
pub struct DevSim {
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
    /// Mapping name prefix the regions are published under.
    pub prefix: String,
}

impl std::fmt::Debug for DevSim {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DevSim")
            .field("prefix", &self.prefix)
            .finish()
    }
}

/// Start the synthetic game and return the provider that reads it.
pub fn start(script: Script) -> io::Result<(DevSim, Box<dyn RegionProvider>)> {
    let prefix = format!("Local\\simtel_synth_{}_", std::process::id());
    let names = Arc::new(backend::Names::default());
    #[cfg(not(windows))]
    let provider: Box<dyn RegionProvider> = Box::new(backend::Provider(names.clone()));
    #[cfg(windows)]
    let provider: Box<dyn RegionProvider> = Box::new(backend::Provider::default());
    let stop = Arc::new(AtomicBool::new(false));
    let (stop2, prefix2) = (stop.clone(), prefix.clone());
    let join = std::thread::Builder::new()
        .name("simtel-devsim".into())
        .spawn(move || {
            let t0 = Instant::now();
            let mut game: Option<Running> = None;
            while !stop2.load(Ordering::Relaxed) {
                let t = t0.elapsed().as_secs_f64();
                let run = script.running(t);
                if run && game.is_none() {
                    let pubs: io::Result<Vec<_>> = NAMES
                        .iter()
                        .zip(SIZES)
                        .map(|(n, size)| backend::create(&names, &format!("{prefix2}{n}"), size))
                        .collect();
                    match pubs {
                        Ok(p) => {
                            let cfg = SynthConfig {
                                build: script.build.clone(),
                                ..SynthConfig::default()
                            };
                            game = Some((SynthGame::new(cfg), p, t));
                        }
                        Err(_) => std::thread::sleep(Duration::from_millis(200)),
                    }
                } else if !run && game.is_some() {
                    game = None;
                    backend::release(&names);
                }
                if let Some((g, pubs, started)) = game.as_mut() {
                    g.set_paused(script.pause_s.is_some_and(|(a, b)| t >= a && t < b));
                    g.advance_to(((t - *started) * 1e9) as u64);
                    pubs[0].write(g.physics());
                    pubs[1].write(g.graphics());
                    pubs[2].write(g.statics());
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            drop(game);
            backend::release(&names);
        })?;
    Ok((
        DevSim {
            stop,
            join: Some(join),
            prefix,
        },
        provider,
    ))
}

impl Drop for DevSim {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_parsing_and_timeline() {
        let s = Script::parse("start=2, pause=6-8,exit=12,restart=15,build=0.11.0").unwrap();
        assert_eq!(
            (s.start_s, s.pause_s, s.exit_s, s.restart_s),
            (2.0, Some((6.0, 8.0)), Some(12.0), Some(15.0))
        );
        assert_eq!(s.build, "0.11.0");
        assert!(!s.running(1.0) && s.running(2.0) && !s.running(12.0) && s.running(15.0));
        assert_eq!(Script::parse("").unwrap(), Script::default());
        for bad in [
            "start",
            "start=x",
            "pause=3",
            "foo=1",
            "build=",
            "start=-1",
            "exit=1e99",
        ] {
            assert!(Script::parse(bad).is_err(), "{bad}");
        }
    }
}
