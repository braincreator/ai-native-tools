//! The FFmpeg adapter: the one place `reel` touches an encoder. Frames are
//! rasterized in parallel across cores and streamed, raw and in order,
//! through the pipe to one FFmpeg process per scene segment — no
//! intermediate files, never a PNG on the video path (design section 8; the
//! parent design, section 5). The segments land in the content-addressed
//! cache and the output MP4 is the concat demuxer's stream copy of them.
//!
//! The settings here are the determinism contract: one codec, one preset,
//! one rate-control mode, a thread count fixed per machine and hashed into
//! the segment cache key, and the bitexact flags that keep the muxer from
//! writing the time of day. Two renders of one timeline on one machine give
//! byte-identical video; across machines byte equality is not promised,
//! which is the design's rule for frames too.

use std::io::{BufWriter, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::{fs, thread};

use agent_contract::{ContractError, ErrorList};
use reel_core::frames::{FrameSlot, render_at};
use reel_core::plan::LayoutError;
use reel_core::{CacheSizes, Renderer, Timeline, rgb24};

/// What can stop the encoding of the uncached segments: the frame the
/// planner could not lay out, the encoder itself, or a render thread that
/// stopped early. The command maps these to the contract's codes.
pub enum EncodeError {
    Layout(LayoutError),
    Encoder(String),
    Threads(String),
}

/// The settings the encoder runs with — the whole of them, so the segment
/// cache key names the bytes a segment was made with.
pub struct EncoderSettings {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// The encoder's thread count, fixed per machine: the same count gives
    /// the same bytes, and the count is hashed into the cache key.
    pub threads: usize,
}

impl EncoderSettings {
    /// The arguments of one segment encode, in order, without the binary.
    pub fn args(&self, out: &Path) -> Vec<String> {
        let mut args: Vec<String> = [
            "-hide_banner",
            "-loglevel",
            "error",
            "-nostdin",
            "-nostats",
            "-f",
            "rawvideo",
            "-pixel_format",
            "rgb24",
            "-video_size",
            &format!("{}x{}", self.width, self.height),
            "-framerate",
            &self.fps.to_string(),
            "-i",
            "pipe:0",
            "-map",
            "0:v:0",
            "-c:v",
            "libx264",
            "-preset",
            "veryfast",
            "-crf",
            "18",
            "-pix_fmt",
            "yuv420p",
            "-threads",
            &self.threads.to_string(),
            "-movflags",
            "+faststart",
            "-fflags",
            "+bitexact",
            "-flags:v",
            "+bitexact",
            "-y",
        ]
        .iter()
        .map(|argument| (*argument).to_owned())
        .collect();
        args.push(out.to_string_lossy().into_owned());
        args
    }

    /// The settings as the cache key hashes them: every argument that
    /// shapes the segment's bytes, and nothing that does not (no path, and
    /// the frame rate arrives through the frame range).
    pub fn label(&self) -> String {
        format!(
            "libx264 preset=veryfast crf=18 pix_fmt=yuv420p threads={} \
             movflags=+faststart bitexact input=rawvideo-rgb24",
            self.threads
        )
    }
}

/// How many render threads the design allows: one per core, so the frames
/// are rendered in parallel across cores. Capped, so a very wide machine
/// does not grow a renderer per core without end.
pub fn render_threads() -> usize {
    parallelism(16)
}

/// The encoder's thread count, fixed per machine and hashed into the cache
/// key.
pub fn encoder_threads() -> usize {
    parallelism(8)
}

fn parallelism(cap: usize) -> usize {
    std::thread::available_parallelism()
        .map_or(1, |count| count.get())
        .clamp(1, cap)
}

/// Finds the `ffmpeg` the `PATH` names. A machine without one is
/// `ENV_FFMPEG_MISSING`, whose hint names the command to install it with.
pub fn find_ffmpeg() -> Result<PathBuf, ErrorList> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    find_in(&path).map_err(|()| missing_ffmpeg_error())
}

/// The `ENV_FFMPEG_MISSING` a machine without ffmpeg gets.
fn missing_ffmpeg_error() -> ErrorList {
    let install = match std::env::consts::OS {
        "macos" => "brew install ffmpeg",
        "linux" => "apt install ffmpeg",
        "windows" => "winget install Gyan.FFmpeg",
        _ => "install it from https://ffmpeg.org",
    };
    ErrorList::one(ContractError::new(
        "ENV_FFMPEG_MISSING",
        "reel render needs ffmpeg, which is not on the PATH",
        format!("install ffmpeg with `{install}`, then run the command again"),
    ))
}

/// The search `find_ffmpeg` runs over one `PATH` value, split out for tests.
fn find_in(path: &std::ffi::OsStr) -> Result<PathBuf, ()> {
    let name = if cfg!(windows) {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    };
    for dir in std::env::split_paths(path) {
        let candidate = dir.join(name);
        if is_executable(&candidate) {
            return Ok(candidate);
        }
    }
    Err(())
}

/// A file exists and may be run: the executable bit is set, where the
/// system has one.
fn is_executable(path: &Path) -> bool {
    let Ok(metadata) = fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// One scene's segment: the frames it holds, the cache key it is stored
/// under, and whether a render can skip it entirely.
pub struct SegmentJob {
    /// The scene's place in the timeline.
    pub scene: usize,
    /// The segment's frames, as positions in `slots`, contiguous.
    pub first: usize,
    pub count: usize,
    /// The cache key the segment is stored under.
    pub key: String,
    /// Whether the cache already holds the segment: then no frame of it is
    /// rendered and no encoder starts for it.
    pub cached: bool,
}

/// Everything the render threads draw with, shared read-only: the timeline,
/// its frame schedule, the bytes their renderers are built from, and the
/// parsed terminal sessions and chart specs the planner consults.
pub struct RenderContext<'a> {
    pub timeline: &'a Timeline,
    pub slots: &'a [FrameSlot],
    pub fonts: &'a [(String, Vec<u8>)],
    pub images: &'a [(String, Vec<u8>)],
    pub sizes: &'a CacheSizes,
    pub sources: &'a crate::commands::Sources,
}

/// Encodes every uncached segment of `jobs`, with `workers` renderer
/// threads, and answers the file path of every segment in order — the
/// cached ones from the cache, the fresh ones from where their store put
/// them (the cache's path when the store took the file, the temporary
/// file's when it could not, so a render never depends on the cache being
/// writable).
///
/// The workers stripe the jobs round-robin and each builds its own
/// [`Renderer`] from the same font and image bytes, so the frames come out
/// byte-identical to a sequential render. The writer — this thread, inside
/// the scope — receives the frames in global order and feeds one encoder
/// per segment it crosses.
pub fn encode_segments(
    ffmpeg: &Path,
    settings: &EncoderSettings,
    context: &RenderContext<'_>,
    jobs: &[SegmentJob],
    cache: &crate::cache::SegmentCache,
    temp_dir: &Path,
    workers: usize,
) -> Result<Vec<PathBuf>, EncodeError> {
    // The frames to render, in order: (job, schedule position) of every
    // frame of every uncached segment.
    let render_jobs: Vec<(usize, usize)> = jobs
        .iter()
        .enumerate()
        .filter(|(_, job)| !job.cached)
        .flat_map(|(index, job)| (job.first..job.first + job.count).map(move |at| (index, at)))
        .collect();

    // Every segment's answer path; the cache hits are filled in up front.
    let mut paths: Vec<PathBuf> = jobs
        .iter()
        .map(|job| {
            if job.cached {
                cache.path(&job.key)
            } else {
                PathBuf::new()
            }
        })
        .collect();
    if render_jobs.is_empty() {
        return Ok(paths);
    }

    // One temporary file per uncached segment, named so that two renders of
    // one machine never share one.
    let temps: Vec<PathBuf> = jobs
        .iter()
        .enumerate()
        .filter(|(_, job)| !job.cached)
        .enumerate()
        .map(|(fresh, _)| {
            temp_dir.join(format!(
                "reel-segment-{}-{}.mp4",
                std::process::id(),
                fresh + 1
            ))
        })
        .collect();

    let failure: std::sync::Mutex<Option<EncodeError>> = std::sync::Mutex::new(None);

    thread::scope(|scope| -> Result<Vec<PathBuf>, EncodeError> {
        // One bounded channel per worker: one frame in flight each, so the
        // pipeline holds about one frame per core and never the video.
        let mut senders = Vec::with_capacity(workers);
        let mut receivers = Vec::with_capacity(workers);
        for _ in 0..workers {
            let (sender, receiver) = mpsc::sync_channel(1);
            senders.push(sender);
            receivers.push(receiver);
        }
        let render_jobs_ref = &render_jobs;
        for (worker, sender) in senders.into_iter().enumerate() {
            let failure = &failure;
            scope.spawn(move || {
                render_stripe(worker, workers, render_jobs_ref, context, sender, failure);
            });
        }

        // The writer: one encoder per segment this pass crosses, the frames
        // fed in global order.
        let mut running: Option<Running> = None;
        let mut fresh = 0usize;
        for (step, (index, _position)) in render_jobs.iter().enumerate() {
            if running.as_ref().is_none_or(|process| process.job != *index) {
                if let Some(process) = running.take() {
                    let job = process.job;
                    paths[job] = finish(process, cache)?;
                }
                running = Some(Running::start(
                    ffmpeg,
                    settings,
                    jobs[*index].key.clone(),
                    temps[fresh].clone(),
                    *index,
                )?);
                fresh += 1;
            }
            // Frame `step` is the `step / workers`-th message of worker
            // `step % workers`, which renders its stripe in order.
            let (_step, bytes) = match receivers[step % workers].recv() {
                Ok(message) => message,
                Err(_) => {
                    let reason = failure.lock().expect("the failure lock").take().unwrap_or(
                        EncodeError::Threads(
                            "a render thread stopped before its frames were ready".to_owned(),
                        ),
                    );
                    return Err(reason);
                }
            };
            let process = running
                .as_mut()
                .expect("the encoder of the current segment");
            if process.stdin.write_all(&bytes).is_err() {
                // The encoder died under us; finishing it reports its own
                // words for why.
                let process = running.take().expect("the encoder of the current segment");
                return Err(match finish(process, cache) {
                    Err(error) => error,
                    Ok(_) => {
                        EncodeError::Encoder("the encoder stopped reading its frames".to_owned())
                    }
                });
            }
        }
        if let Some(process) = running.take() {
            let job = process.job;
            paths[job] = finish(process, cache)?;
        }
        Ok(paths)
    })
}

/// One worker's stripe: every `workers`-th job from `worker` on, each frame
/// planned and drawn and sent to the writer as raw RGB, in order. The
/// writer consumes one frame per step from the same arithmetic, so the
/// stripes taken round-robin are the whole job list in order.
fn render_stripe(
    worker: usize,
    workers: usize,
    render_jobs: &[(usize, usize)],
    context: &RenderContext<'_>,
    sender: mpsc::SyncSender<(usize, Vec<u8>)>,
    failure: &std::sync::Mutex<Option<EncodeError>>,
) {
    let RenderContext {
        timeline,
        slots,
        fonts,
        images,
        sizes,
        sources,
    } = *context;
    // The parameters stay explicit: this is the body of one thread, and its
    // caller is the only place that builds them.
    let mut renderer = match Renderer::new(fonts.to_vec()) {
        Ok(renderer) => renderer,
        Err(failures) => {
            record(
                failure,
                EncodeError::Threads(format!(
                    "a render thread could not build its renderer: {failures:?}"
                )),
            );
            return;
        }
    };
    if let Err(failures) = renderer.load_images(images.to_vec()) {
        record(
            failure,
            EncodeError::Threads(format!(
                "a render thread could not load the images: {failures:?}"
            )),
        );
        return;
    }
    let inputs = reel_core::plan::Inputs {
        images: sizes,
        terminals: sources,
        charts: sources,
    };
    for step in (worker..render_jobs.len()).step_by(workers) {
        let (_index, position) = render_jobs[step];
        let pixmap = match render_at(timeline, slots[position].time, 1.0, &inputs, &mut renderer) {
            Ok(pixmap) => pixmap,
            Err(layout) => {
                record(failure, EncodeError::Layout(layout));
                return;
            }
        };
        if sender.send((step, rgb24(&pixmap))).is_err() {
            // The writer is gone: the render is over for us.
            return;
        }
    }
}

fn record(failure: &std::sync::Mutex<Option<EncodeError>>, error: EncodeError) {
    let mut guard = failure.lock().expect("the failure lock");
    if guard.is_none() {
        *guard = Some(error);
    }
}

/// One encoder process with its stdin and its stderr reader.
struct Running {
    job: usize,
    key: String,
    child: Child,
    stdin: BufWriter<ChildStdin>,
    temp: PathBuf,
    stderr: thread::JoinHandle<Vec<u8>>,
}

impl Running {
    fn start(
        ffmpeg: &Path,
        settings: &EncoderSettings,
        key: String,
        temp: PathBuf,
        job: usize,
    ) -> Result<Self, EncodeError> {
        let mut child = Command::new(ffmpeg)
            .args(settings.args(&temp))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| EncodeError::Encoder(format!("ffmpeg cannot be started: {error}")))?;
        let stdin = BufWriter::with_capacity(
            1 << 20,
            child
                .stdin
                .take()
                .expect("the encoder's stdin was asked for"),
        );
        let mut pipe = child
            .stderr
            .take()
            .expect("the encoder's stderr was asked for");
        let stderr = thread::spawn(move || {
            let mut collected = Vec::new();
            let _ = pipe.read_to_end(&mut collected);
            collected
        });
        Ok(Self {
            job,
            key,
            child,
            stdin,
            temp,
            stderr,
        })
    }
}

/// Closes one encoder's stdin, waits for it, and moves the finished segment
/// into the cache under its key. Answers the path the segment finally lives
/// at: the cache's when the store took the file, the temporary file's when
/// it did not, so the concat still finds it.
fn finish(process: Running, cache: &crate::cache::SegmentCache) -> Result<PathBuf, EncodeError> {
    let Running {
        job: _,
        key,
        mut child,
        mut stdin,
        temp,
        stderr,
    } = process;
    let flushed = stdin.flush();
    drop(stdin);
    let status = child
        .wait()
        .map_err(|error| EncodeError::Encoder(format!("ffmpeg cannot be waited for: {error}")))?;
    let collected = stderr.join().unwrap_or_default();
    let reason = String::from_utf8_lossy(&collected).trim().to_owned();
    if flushed.is_err() || !status.success() {
        let detail = if reason.is_empty() {
            format!("the encoder exited with {status}")
        } else {
            format!("the encoder exited with {status}: {reason}")
        };
        return Err(EncodeError::Encoder(detail));
    }
    cache.store(&key, &temp);
    if cache.contains(&key) {
        Ok(cache.path(&key))
    } else {
        Ok(temp)
    }
}

/// Concatenates the per-scene segments into the output MP4: the concat
/// demuxer reading the list, the streams copied untouched, the same
/// bitexact and faststart settings the segments were written with. The
/// output is written to a temporary file beside `out` and renamed into
/// place, so a failure never leaves a partial video.
pub fn concat(
    ffmpeg: &Path,
    segments: &[PathBuf],
    out: &Path,
    temp_dir: &Path,
) -> Result<(), ErrorList> {
    let list = temp_dir.join(format!("reel-concat-{}.txt", std::process::id()));
    let entries = segments
        .iter()
        .map(|path| {
            let absolute = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
            format!(
                "file '{}'",
                absolute.to_string_lossy().replace('\'', "'\\''")
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let temporary = out.with_extension(format!("reel-{}.tmp.mp4", std::process::id()));
    let result = assemble(ffmpeg, &list, &entries, &temporary, out);
    let _ = fs::remove_file(&list);
    result
}

fn assemble(
    ffmpeg: &Path,
    list: &Path,
    entries: &str,
    temporary: &Path,
    out: &Path,
) -> Result<(), ErrorList> {
    fs::write(list, entries).map_err(|error| {
        ErrorList::one(ContractError::new(
            "TOOL_ENCODE",
            format!("cannot write the concat list: {error}"),
            "check that the temporary directory is writable",
        ))
    })?;
    let output = Command::new(ffmpeg)
        .arg("-hide_banner")
        .arg("-loglevel")
        .arg("error")
        .arg("-nostdin")
        .arg("-f")
        .arg("concat")
        .arg("-safe")
        .arg("0")
        .arg("-i")
        .arg(list)
        .arg("-c")
        .arg("copy")
        .arg("-f")
        .arg("mp4")
        .arg("-movflags")
        .arg("+faststart")
        .arg("-fflags")
        .arg("+bitexact")
        .arg("-y")
        .arg(temporary)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|error| {
            ErrorList::one(ContractError::new(
                "TOOL_ENCODE",
                format!("ffmpeg cannot be started: {error}"),
                "check that ffmpeg runs, then try again",
            ))
        })?;
    if !output.status.success() {
        let reason = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(ErrorList::one(ContractError::new(
            "TOOL_ENCODE",
            if reason.is_empty() {
                format!(
                    "the video cannot be assembled: ffmpeg exited with {}",
                    output.status
                )
            } else {
                format!("the video cannot be assembled: {reason}")
            },
            "render again; if the error stays, it is a bug in the tool, and report it to the maintainers",
        )));
    }
    fs::rename(temporary, out).map_err(|error| {
        let _ = fs::remove_file(temporary);
        ErrorList::one(ContractError::new(
            "INPUT_OUT_WRITE",
            format!("cannot write {}: {error}", out.display()),
            "check that the directory exists and is writable, or choose another path with --out",
        ))
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> EncoderSettings {
        EncoderSettings {
            width: 320,
            height: 240,
            fps: 10,
            threads: 4,
        }
    }

    #[test]
    fn the_encoder_args_carry_every_determinism_setting() {
        let args = settings().args(Path::new("/tmp/segment.mp4"));
        let text = args.join(" ");
        for flag in [
            "-f rawvideo",
            "-pixel_format rgb24",
            "-video_size 320x240",
            "-framerate 10",
            "-i pipe:0",
            "-c:v libx264",
            "-preset veryfast",
            "-crf 18",
            "-pix_fmt yuv420p",
            "-threads 4",
            "-movflags +faststart",
            "-fflags +bitexact",
            "-flags:v +bitexact",
        ] {
            assert!(text.contains(flag), "the args are missing {flag}: {text}");
        }
        // The output is the last argument, and the input is the pipe.
        assert_eq!(args.last().unwrap(), "/tmp/segment.mp4");
    }

    #[test]
    fn the_label_names_the_settings_and_no_path() {
        let label = settings().label();
        for part in [
            "libx264",
            "preset=veryfast",
            "crf=18",
            "threads=4",
            "yuv420p",
        ] {
            assert!(label.contains(part), "the label is missing {part}: {label}");
        }
        assert!(!label.contains('/'), "the label carries no path: {label}");
        // The same settings give the same label, byte for byte.
        assert_eq!(label, settings().label());
        let other = EncoderSettings {
            threads: 2,
            ..settings()
        };
        assert_ne!(
            other.label(),
            label,
            "a different thread count is another key"
        );
    }

    #[test]
    fn the_threads_come_from_the_machine_and_stay_capped() {
        assert!((1..=16).contains(&render_threads()));
        assert!((1..=8).contains(&encoder_threads()));
    }

    #[test]
    fn a_path_without_ffmpeg_is_an_environment_error() {
        let error = find_in(std::ffi::OsStr::new("/nonexistent-reel-bin"));
        assert!(error.is_err(), "an empty path holds no ffmpeg");
        // The error that search produces names the install command.
        let error = missing_ffmpeg_error();
        assert_eq!(error.0[0].code, "ENV_FFMPEG_MISSING");
        assert!(
            error.0[0].hint.contains("install ffmpeg"),
            "the hint names how to install: {}",
            error.0[0].hint
        );
    }

    #[test]
    fn the_search_finds_an_executable_ffmpeg() {
        let dir = std::env::temp_dir().join(format!("reel-ffmpeg-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let fake = dir.join(if cfg!(windows) {
            "ffmpeg.exe"
        } else {
            "ffmpeg"
        });
        std::fs::write(&fake, b"").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let found = find_in(std::ffi::OsStr::new(&dir)).expect("the fake ffmpeg is found");
        assert_eq!(found, fake);
        // A file without the executable bit is not ffmpeg.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o644)).unwrap();
            assert!(find_in(std::ffi::OsStr::new(&dir)).is_err());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
