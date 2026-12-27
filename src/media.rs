use crate::Result;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    fs,
    io::{BufRead, BufReader, Read},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::Duration,
};
use tauri::{AppHandle, Emitter};

pub static STOP: AtomicBool = AtomicBool::new(false);

pub fn tool(name: &str) -> PathBuf {
    let root = std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .join("tools");
    let file = format!("{name}.exe");
    if root.join(&file).exists() {
        return root.join(file);
    }
    #[cfg(any(debug_assertions, test))]
    {
        let local = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tools")
            .join(&file);
        if local.exists() {
            return local;
        }
    }
    file.into()
}

fn program(name: &str) -> Command {
    let mut cmd = Command::new(tool(name));
    cmd.creation_flags(0x08000000).stdin(Stdio::null());
    cmd
}
fn check() -> Result<()> {
    if STOP.load(Ordering::SeqCst) {
        Err("ยกเลิกแล้ว".into())
    } else {
        Ok(())
    }
}

// Drain both pipes while waiting so large metadata and progress cannot block the child.
fn run(cmd: &mut Command, app: Option<&AppHandle>) -> Result<String> {
    check()?;
    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{:?} {e}", cmd.get_program()))?;
    let stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let handle = app.cloned();
    let output = thread::spawn(move || {
        let mut out = String::new();
        for line in BufReader::new(stdout)
            .lines()
            .map_while(std::result::Result::ok)
        {
            if let Some(percent) = line.strip_prefix("SV:") {
                if let Some(a) = &handle {
                    let _ = a.emit("progress", percent.trim());
                }
            } else {
                out.push_str(&line);
                out.push('\n');
            }
        }
        out
    });
    let errors = thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stderr.read_to_end(&mut buf);
        String::from_utf8_lossy(&buf).into_owned()
    });
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break status;
        }
        if STOP.load(Ordering::SeqCst) {
            let _ = program("taskkill")
                .args(["/PID", &child.id().to_string(), "/T", "/F"])
                .status();
            let _ = child.kill();
            let _ = child.wait();
            return Err("ยกเลิกแล้ว".into());
        }
        thread::sleep(Duration::from_millis(80));
    };
    let out = output.join().unwrap_or_default();
    let err = errors.join().unwrap_or_default();
    check()?;
    if !status.success() {
        return Err(err
            .lines()
            .rev()
            .find(|s| !s.is_empty())
            .unwrap_or("ประมวลผลไม่สำเร็จ")
            .to_string());
    }
    Ok(if out.trim().is_empty() { err } else { out })
}

pub fn url(id: &str) -> Result<String> {
    if id.len() != 11
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err("รหัสวิดีโอไม่ถูกต้อง".into());
    }
    Ok(format!("https://www.youtube.com/watch?v={id}"))
}
fn ytdlp(id: &str) -> Result<Command> {
    let mut c = program("yt-dlp");
    c.args([
        "--ignore-config",
        "--no-playlist",
        "--no-warnings",
        "--encoding",
        "utf-8",
        "--windows-filenames",
        "--ffmpeg-location",
    ])
    .arg(tool("ffmpeg"))
    .arg("--js-runtimes")
    .arg(format!("deno:{}", tool("deno").display()))
    .arg(url(id)?);
    Ok(c)
}
pub fn info(id: &str) -> Result<Value> {
    let data = run(ytdlp(id)?.args(["-J", "--skip-download"]), None)?;
    let v: Value = serde_json::from_str(&data).map_err(|e| e.to_string())?;
    Ok(json!({"title":v["title"],"duration":v["duration"]}))
}
pub fn preview(id: &str, path: &Path) -> Result<Value> {
    let stream = run(
        ytdlp(id)?.args([
            "--match-filter",
            "!is_live",
            "-f",
            "bestaudio[protocol=https]/best[protocol=https]",
            "-g",
        ]),
        None,
    )?;
    if !stream.starts_with("https://") || stream.lines().count() != 1 {
        return Err("ไม่มีสตรีมตัวอย่างสำหรับวิดีโอนี้".into());
    }
    analyze_preview(Path::new(stream.trim()), path)
}

// Decode once. Output 1 scans the whole stream, output 2 stores only the audition clip.
fn analyze_preview(input: &Path, path: &Path) -> Result<Value> {
    let log = run(
        program("ffmpeg")
            .args([
                "-nostats",
                "-hide_banner",
                "-y",
                "-rw_timeout",
                "20000000",
                "-i",
            ])
            .arg(input)
            .args([
                "-map",
                "0:a:0",
                "-af",
                "loudnorm=print_format=json",
                "-f",
                "null",
                "-",
                "-map",
                "0:a:0",
                "-t",
                "30",
                "-c:a",
                "pcm_f32le",
                "-f",
                "wav",
            ])
            .arg(path),
        None,
    )?;
    let (i, tp) = parse_measurement(&log)?;
    if !i.is_finite() || !tp.is_finite() {
        return Err("วัดระดับเสียงไม่ได้ อาจเป็นช่วงเงียบ".into());
    }
    let mut gains = json!({});
    for level in [
        Level::Off,
        Level::Headroom,
        Level::Youtube,
        Level::YoutubeBoost,
        Level::Apple,
        Level::Normal,
        Level::Quiet,
        Level::Loud,
        Level::Broadcast,
    ] {
        let name = serde_json::to_value(&level).unwrap();
        gains[name.as_str().unwrap()] = json!(level.gain(i, tp)?);
    }
    for goal in -30..=-8 {
        gains[goal.to_string()] = json!(Level::Custom(goal).gain(i, tp)?);
    }
    Ok(json!({"lufs":i,"peak":tp,"gains":gains}))
}
#[derive(Deserialize, serde::Serialize, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Off,
    Headroom,
    Youtube,
    YoutubeBoost,
    Apple,
    Normal,
    Quiet,
    Loud,
    Broadcast,
    Custom(i32),
}
impl Level {
    fn target(&self) -> Result<Option<i32>> {
        Ok(match self {
            Self::Off | Self::Headroom => None,
            Self::Youtube | Self::YoutubeBoost | Self::Normal => Some(-14),
            Self::Apple => Some(-16),
            Self::Quiet => Some(-19),
            Self::Loud => Some(-11),
            Self::Broadcast => Some(-23),
            Self::Custom(v @ -30..=-8) => Some(*v),
            _ => return Err("ระดับเสียงไม่ถูกต้อง".into()),
        })
    }
    fn gain(&self, i: f64, tp: f64) -> Result<f64> {
        if matches!(self, Self::Headroom) {
            return if tp.is_finite() {
                Ok((-1. - tp).min(0.))
            } else {
                Err("วัดพีคไม่ได้".into())
            };
        }
        let Some(target) = self.target()? else {
            return Ok(0.);
        };
        if !i.is_finite() || !tp.is_finite() {
            return Err("วัดความดังไม่ได้".into());
        }
        // A quiet track may still have a transient above the headroom threshold.
        // The down-only preset must leave such tracks untouched.
        if matches!(self, Self::Youtube) && i <= target as f64 {
            return Ok(0.);
        }
        let gain = (target as f64 - i).min(-1. - tp);
        Ok(match self {
            Self::YoutubeBoost => gain.max(0.),
            _ => gain,
        })
    }
}
fn measure(path: &Path) -> Result<(f64, f64)> {
    let s = run(
        program("ffmpeg")
            .args(["-nostats", "-hide_banner", "-i"])
            .arg(path)
            .args([
                "-map",
                "0:a:0",
                "-af",
                "loudnorm=print_format=json",
                "-f",
                "null",
                "-",
            ]),
        None,
    )?;
    parse_measurement(&s)
}
fn parse_measurement(s: &str) -> Result<(f64, f64)> {
    let data = s
        .rfind('{')
        .zip(s.rfind('}'))
        .filter(|(a, b)| a < b)
        .ok_or("อ่านผลความดังไม่ได้")?;
    let v: Value = serde_json::from_str(&s[data.0..=data.1]).map_err(|e| e.to_string())?;
    let number = |k: &str| {
        v[k].as_str()
            .and_then(|x| x.parse::<f64>().ok())
            .ok_or("วัดความดังไม่ได้")
    };
    Ok((number("input_i")?, number("input_tp")?))
}
#[derive(Deserialize)]
pub struct Options {
    pub format: String,
    pub quality: u32,
    pub level: Level,
    pub tags: bool,
    pub jpg: bool,
}
impl Options {
    fn selector(&self) -> Result<String> {
        match self.format.as_str() {
            "mp4" if [0, 360, 480, 720, 1080, 1440, 2160].contains(&self.quality) => {
                let h = if self.quality == 0 {
                    String::new()
                } else {
                    format!("[height<={}]", self.quality)
                };
                Ok(format!(
                    "bv[ext=mp4]{h}+ba[ext=m4a]/b[ext=mp4]{h}/bv{h}+ba/b{h}"
                ))
            }
            "mp3" if [128, 192, 256, 320].contains(&self.quality) => Ok("ba/b".into()),
            "flac" | "wav" => Ok("ba/b".into()),
            _ => Err("รูปแบบหรือคุณภาพไม่ถูกต้อง".into()),
        }
    }
}
fn encode(
    source: &Path,
    dest: &Path,
    o: &Options,
    gain: f64,
    meta: &Value,
    cover: Option<&Path>,
) -> Result<bool> {
    let mut c = program("ffmpeg");
    // Check decoded sample peaks before integer conversion, without applying gain.
    let inspect = gain == 0. && o.format != "mp4";
    c.args([
        "-hide_banner",
        "-nostats",
        "-v",
        if inspect { "info" } else { "error" },
        "-y",
        "-i",
    ])
    .arg(source);
    let embed = o.tags && o.format == "mp3";
    if let Some(pic) = cover.filter(|_| embed) {
        c.arg("-i").arg(pic);
        c.args([
            "-map",
            "1:v",
            "-c:v",
            "copy",
            "-disposition:v",
            "attached_pic",
            "-metadata:s:v",
            "comment=Cover (front)",
        ]);
    }
    c.args(["-map", "0:a:0"]);
    if gain != 0. {
        c.args(["-af", &format!("volume={gain:.5}dB:precision=double")]);
    } else if inspect {
        c.args([
            "-af",
            "astats=measure_perchannel=none:measure_overall=Peak_level",
        ]);
    }
    match o.format.as_str() {
        "mp4" => {
            c.args(["-map", "0:v:0", "-c:v", "copy", "-movflags", "+faststart"]);
            if gain == 0. {
                c.args(["-c:a", "copy"]);
            } else {
                c.args(["-c:a", "aac", "-b:a", "320k"]);
            }
        }
        "mp3" => {
            c.args([
                "-c:a",
                "libmp3lame",
                "-b:a",
                &format!("{}k", o.quality),
                "-id3v2_version",
                "3",
            ]);
            if embed {
                for (tag, key) in [
                    (
                        "title",
                        if meta["track"].is_string() {
                            "track"
                        } else {
                            "title"
                        },
                    ),
                    ("artist", "artist"),
                    ("album", "album"),
                    ("date", "release_year"),
                    ("comment", "webpage_url"),
                    ("publisher", "channel"),
                ] {
                    let v = &meta[key];
                    if !v.is_null() {
                        c.arg("-metadata").arg(format!(
                            "{tag}={}",
                            v.as_str()
                                .map(str::to_string)
                                .unwrap_or_else(|| v.to_string())
                        ));
                    }
                }
            }
        }
        "flac" => {
            c.args(["-c:a", "flac", "-sample_fmt", "s32"]);
        }
        "wav" => {
            c.args(["-c:a", "pcm_s24le"]);
        }
        _ => return Err("ชนิดไฟล์ไม่ถูกต้อง".into()),
    }
    let log = run(c.arg(dest), None)?;
    Ok(inspect
        && log
            .lines()
            .filter_map(|s| s.split_once("Peak level dB: "))
            .any(|(_, value)| value.trim().parse::<f64>().is_ok_and(|peak| peak > 0.)))
}

fn base(folder: &Path, title: &str) -> PathBuf {
    let name: String = title
        .chars()
        .take(100)
        .map(|ch| {
            if ch.is_control() || r#"<>:"/\|?*"#.contains(ch) {
                '_'
            } else {
                ch
            }
        })
        .collect();
    let name = name.trim_matches([' ', '.']);
    let mut name = if name.is_empty() {
        "StreamVault".into()
    } else {
        name.to_string()
    };
    let upper = name.split('.').next().unwrap().to_ascii_uppercase();
    if matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((upper.starts_with("COM") || upper.starts_with("LPT")) && upper.len() == 4)
    {
        name.insert(0, '_')
    }
    for i in 1.. {
        let stem = if i == 1 {
            name.clone()
        } else {
            format!("{name} ({i})")
        };
        if ["jpg", "mp3", "mp4", "flac", "wav"]
            .iter()
            .all(|ext| !folder.join(format!("{stem}.{ext}")).exists())
        {
            return folder.join(format!("{stem}.tmp"));
        }
    }
    unreachable!()
}
pub fn download(app: &AppHandle, folder: &Path, id: &str, o: &Options) -> Result<Value> {
    collect(ytdlp(id)?, Some(app), folder, id, o)
}

fn collect(
    mut cmd: Command,
    app: Option<&AppHandle>,
    folder: &Path,
    id: &str,
    o: &Options,
) -> Result<Value> {
    let target = o.level.target()?;
    fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    let tmp = tempfile::tempdir_in(folder).map_err(|e| e.to_string())?;
    let dir = tmp.path();
    cmd.current_dir(dir).args([
        "--newline",
        "--progress",
        "--progress-template",
        "download:SV:%(progress._percent_str)s",
        "--write-info-json",
        "--no-clean-info-json",
        "-o",
        "source.%(ext)s",
        "-f",
        &o.selector()?,
    ]);
    if o.format == "mp4" {
        cmd.args(["--merge-output-format", "mp4"]);
    }
    let art = o.jpg || (o.tags && o.format == "mp3");
    if art {
        cmd.arg("--write-thumbnail");
    }
    run(&mut cmd, app)?;
    let meta: Value =
        serde_json::from_slice(&fs::read(dir.join("source.info.json")).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
    let source = dir.join(format!(
        "source.{}",
        meta["ext"].as_str().ok_or("ไม่มีชนิดไฟล์")?
    ));
    let title = meta["title"].as_str().unwrap_or(id);
    let dest = base(folder, title).with_extension(&o.format);
    let file = dir.join(format!("output.{}", o.format));
    let pic = dir.join("cover.jpg");
    let mut warnings = vec![];
    if art {
        if let Some(img) = ["jpg", "webp", "png", "avif", "jpeg"]
            .iter()
            .map(|ext| dir.join(format!("source.{ext}")))
            .find(|p| p.exists())
        {
            let _ = run(
                program("ffmpeg")
                    .args(["-v", "error", "-i"])
                    .arg(img)
                    .args(["-frames:v", "1", "-q:v", "2"])
                    .arg(&pic),
                None,
            );
        }
        if !pic.exists() {
            warnings.push("ไม่มีภาพปก")
        }
    }
    let mut gain = 0.;
    if !matches!(o.level, Level::Off) {
        if let Some(a) = app {
            let _ = a.emit("progress", "วัดความดัง");
        }
        let (i, tp) = measure(&source)?;
        if (i.is_finite() || matches!(o.level, Level::Headroom)) && tp.is_finite() {
            gain = o.level.gain(i, tp)?;
            if target.is_some_and(|goal| i + gain < goal as f64 - 0.1) {
                warnings.push(if matches!(o.level, Level::Youtube) && gain == 0. {
                    "เสียงเดิมเบากว่าเป้าหมาย"
                } else {
                    "จำกัดเกนตามพีค"
                });
            }
        } else {
            warnings.push("วัดความดังไม่ได้ คงระดับเดิม");
        }
    }
    if let Some(a) = app {
        let _ = a.emit("progress", "บันทึกไฟล์");
    }
    if o.format == "mp4" && gain == 0. && source.extension() == file.extension() {
        fs::rename(&source, &file).map_err(|e| e.to_string())?;
    } else {
        let cover = pic.exists().then_some(pic.as_path());
        let over = match encode(&source, &file, o, gain, &meta, cover) {
            Err(_) if o.tags && o.format == "mp3" && cover.is_some() => {
                warnings.push("ฝังภาพไม่ได้");
                encode(&source, &file, o, gain, &meta, None)?
            }
            result => result?,
        };
        if over {
            warnings.push("พีคต้นฉบับเกิน 0 dBFS เสี่ยงเสียงแตก แนะนำโหมดเผื่อพีค");
        }
    }
    check()?;
    fs::hard_link(&file, &dest)
        .or_else(|_| {
            let mut out = fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&dest)?;
            std::io::copy(&mut fs::File::open(&file)?, &mut out).map(|_| ())
        })
        .map_err(|e| e.to_string())?;
    if o.jpg && pic.exists() && fs::rename(pic, dest.with_extension("jpg")).is_err() {
        warnings.push("บันทึก JPG ไม่ได้")
    }
    Ok(
        json!({"video_id":id,"url":url(id)?,"title":title,"path":dest,"format":o.format,"quality":o.quality,"gain":gain,"target":target,"warning":warnings.join(", "),"downloaded_at":chrono::Utc::now().to_rfc3339()}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview_uses_whole_track_for_every_preset() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("input.wav");
        let clip = dir.path().join("preview.wav");
        run(
            program("ffmpeg")
                .args([
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "sine=duration=35:sample_rate=48000",
                    "-af",
                    "volume=enable='lt(t,30)':volume=0.1",
                ])
                .arg(&input),
            None,
        )
        .unwrap();
        let metrics = analyze_preview(&input, &clip).unwrap();
        let (i, tp) = measure(&input).unwrap();
        assert_eq!(metrics["lufs"], i);
        assert_eq!(metrics["peak"], tp);
        assert!(measure(&clip).unwrap().0 < i - 10.);
        assert_eq!(metrics["gains"]["off"], 0.);
        assert_eq!(
            metrics["gains"]["youtubeboost"],
            Level::YoutubeBoost.gain(i, tp).unwrap()
        );
        for goal in -30..=-8 {
            assert_eq!(
                metrics["gains"][goal.to_string()],
                Level::Custom(goal).gain(i, tp).unwrap()
            );
        }
        let duration = run(
            program("ffprobe")
                .args([
                    "-v",
                    "error",
                    "-show_entries",
                    "format=duration",
                    "-of",
                    "csv=p=0",
                ])
                .arg(clip),
            None,
        )
        .unwrap();
        assert_eq!(duration.trim().parse::<f64>().unwrap(), 30.);
    }
    #[test]
    fn detect_overflow_and_apply_headroom() {
        let tmp = tempfile::tempdir().unwrap();
        let input = tmp.path().join("float.wav");
        let output = tmp.path().join("test.flac");
        run(
            program("ffmpeg")
                .args([
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "sine=frequency=1000:duration=2:sample_rate=48000",
                    "-af",
                    "volume=9",
                    "-c:a",
                    "pcm_f32le",
                ])
                .arg(&input),
            None,
        )
        .unwrap();
        let o = Options {
            format: "flac".into(),
            quality: 0,
            level: Level::Off,
            tags: false,
            jpg: false,
        };
        assert!(encode(&input, &output, &o, 0., &Value::Null, None).unwrap());
        let (i, tp) = measure(&input).unwrap();
        assert!(tp > 0.);
        let gain = Level::Headroom.gain(i, tp).unwrap();
        assert!(!encode(&input, &output, &o, gain, &Value::Null, None).unwrap());
        assert!((measure(&output).unwrap().1 + 1.).abs() < 0.05);
    }
    #[test]
    fn levels() {
        assert_eq!(Level::Off.gain(-24., -9.).unwrap(), 0.);
        assert_eq!(Level::Headroom.gain(-10., 0.75).unwrap(), -1.75);
        assert_eq!(Level::Headroom.gain(-20., -2.).unwrap(), 0.);
        assert_eq!(Level::Youtube.gain(-20., -10.).unwrap(), 0.);
        assert_eq!(Level::Youtube.gain(-20., -0.2).unwrap(), 0.);
        assert_eq!(Level::Youtube.gain(-14., -0.2).unwrap(), 0.);
        assert_eq!(Level::Youtube.gain(-10., -1.).unwrap(), -4.);
        assert_eq!(Level::YoutubeBoost.gain(-20., -10.).unwrap(), 6.);
        assert_eq!(Level::YoutubeBoost.gain(-10., -1.).unwrap(), 0.);
        assert_eq!(Level::YoutubeBoost.gain(-20., -2.).unwrap(), 1.);
        assert_eq!(Level::Apple.gain(-20., -10.).unwrap(), 4.);
        assert_eq!(Level::Apple.gain(-10., -1.).unwrap(), -6.);
        assert_eq!(Level::Normal.gain(-20., -5.).unwrap(), 4.);
        assert_eq!(Level::Loud.gain(-15., -9.).unwrap(), 4.);
        assert_eq!(Level::Quiet.gain(-15., -9.).unwrap(), -4.);
        assert_eq!(Level::Broadcast.gain(-15., -9.).unwrap(), -8.);
        assert!(Level::Custom(-7).target().is_err());
        assert!(Level::Custom(-31).target().is_err());
        assert!(Level::Normal.gain(f64::NEG_INFINITY, -4.).is_err());
    }
    #[test]
    fn names_and_urls() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("A.B.mp3"), "").unwrap();
        assert!(base(dir.path(), "A.B")
            .with_extension("flac")
            .ends_with("A.B (2).flac"));
        assert!(base(dir.path(), "CON").ends_with("_CON.tmp"));
        assert!(url("../bad/path").is_err());
    }
    #[test]
    fn offline_download_with_cover() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let audio = dir.join("tone.wav");
        let cover = dir.join("image.jpg");
        run(
            program("ffmpeg")
                .args(["-v", "error", "-f", "lavfi", "-i", "sine=duration=3"])
                .arg(&audio),
            None,
        )
        .unwrap();
        run(
            program("ffmpeg")
                .args([
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "color=blue:size=64x64",
                    "-frames:v",
                    "1",
                ])
                .arg(&cover),
            None,
        )
        .unwrap();
        let info = dir.join("fixture.json");
        let id = "test1234567";
        let data = json!({"id":id,"title":"ทดสอบ","artist":"Test","extractor":"generic","extractor_key":"Generic","webpage_url":url(id).unwrap(),"url":tauri::Url::from_file_path(audio).unwrap().as_str(),"ext":"wav","vcodec":"none","acodec":"pcm_s16le","thumbnail":tauri::Url::from_file_path(cover).unwrap().as_str()});
        fs::write(&info, data.to_string()).unwrap();
        let mut cmd = program("yt-dlp");
        cmd.args([
            "--ignore-config",
            "--no-warnings",
            "--enable-file-urls",
            "--load-info-json",
        ])
        .arg(info);
        let opts = Options {
            format: "mp3".into(),
            quality: 320,
            level: Level::Normal,
            tags: true,
            jpg: true,
        };
        let row = collect(cmd, None, dir, id, &opts).unwrap();
        let path = Path::new(row["path"].as_str().unwrap());
        assert!(path.with_extension("jpg").exists(), "{row}");
        let tags = run(
            program("ffprobe")
                .args(["-v", "error", "-show_streams", "-show_format"])
                .arg(path),
            None,
        )
        .unwrap();
        assert!(tags.contains("attached_pic=1") && tags.contains("artist=Test"));
        assert!((measure(path).unwrap().0 + 14.).abs() < 0.4);
    }
    #[test]
    fn audio_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("input.mp4");
        run(
            program("ffmpeg")
                .args([
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "color=black:size=64x64:duration=3",
                    "-f",
                    "lavfi",
                    "-i",
                    "sine=frequency=440:sample_rate=48000:duration=3",
                    "-c:v",
                    "libx264",
                    "-c:a",
                    "aac",
                ])
                .arg(&source),
            None,
        )
        .unwrap();
        let (i, tp) = measure(&source).unwrap();
        for (format, level) in [
            ("wav", Level::Off),
            ("flac", Level::Normal),
            ("mp3", Level::Custom(-18)),
            ("mp4", Level::Quiet),
            ("wav", Level::Apple),
            ("flac", Level::YoutubeBoost),
        ] {
            let gain = level.gain(i, tp).unwrap();
            let target = level.target().unwrap().map(f64::from).unwrap_or(i);
            let o = Options {
                format: format.into(),
                quality: 320,
                level,
                tags: true,
                jpg: false,
            };
            let dest = tmp.path().join(format!("out.{format}"));
            encode(&source, &dest, &o, gain, &json!({"title":"ทดสอบ"}), None).unwrap();
            let (after, peak) = measure(&dest).unwrap();
            println!("{format} {i} -> {after} LUFS, {peak} dBTP");
            assert!((after - target).abs() < 0.4 && peak < 0.);
        }
    }
}

#[cfg(test)]
mod audit;
