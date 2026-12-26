//! Opt-in measurements on local fixtures. Only the CSV reports persist.
use super::*;
use std::io::Write;

fn stats(path: &Path) -> (f64, f64, f64) {
    let s = run(
        program("ffmpeg")
            .args(["-hide_banner", "-nostats", "-xerror", "-i"])
            .arg(path)
            .args([
                "-map",
                "0:a:0",
                "-af",
                "ebur128=peak=true:framelog=verbose",
                "-f",
                "null",
                "-",
            ]),
        None,
    )
    .unwrap();
    let metric = |key: &str| {
        s.lines()
            .rev()
            .find_map(|l| l.trim().strip_prefix(key))
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .parse()
            .unwrap()
    };
    (metric("I:"), metric("Peak:"), metric("LRA:"))
}

fn pcm(path: &Path) -> Vec<f32> {
    let bytes = program("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(path)
        .args(["-map", "0:a:0", "-t", "15", "-f", "f32le", "-"])
        .output()
        .unwrap();
    assert!(bytes.status.success());
    bytes
        .stdout
        .as_chunks::<4>()
        .0
        .iter()
        .copied()
        .map(f32::from_le_bytes)
        .collect()
}

fn probe(path: &Path) -> Value {
    let s = run(
        program("ffprobe")
            .args([
                "-v",
                "error",
                "-select_streams",
                "a:0",
                "-show_entries",
                "stream=codec_name,sample_rate,channels:format=duration",
                "-of",
                "json",
            ])
            .arg(path),
        None,
    )
    .unwrap();
    serde_json::from_str(&s).unwrap()
}

fn audit(path: PathBuf, format: &str) {
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join(format!("test.{format}"));
    let mut report = fs::File::create(path.with_extension(format!("{format}.csv"))).unwrap();
    writeln!(
        report,
        "preset,gain_db,lufs,peak_dbtp,lra_lu,snr_15s_db,duration_s,sample_rate,channels,codec"
    )
    .unwrap();
    let (i, tp) = measure(&path).unwrap();
    let (original, peak, lra) = stats(&path);
    let reference = pcm(&path);
    let input = probe(&path);
    let duration = |v: &Value| {
        v["format"]["duration"]
            .as_str()
            .unwrap()
            .parse::<f64>()
            .unwrap()
    };
    let stream = &input["streams"][0];
    writeln!(
        report,
        "Input,0,{original},{peak},{lra},,{},{},{},{}",
        duration(&input),
        stream["sample_rate"],
        stream["channels"],
        stream["codec_name"]
    )
    .unwrap();
    for level in [
        Level::Off,
        Level::Youtube,
        Level::YoutubeBoost,
        Level::Apple,
        Level::Normal,
        Level::Quiet,
        Level::Loud,
        Level::Broadcast,
        Level::Custom(-18),
    ] {
        let gain = level.gain(i, tp).unwrap();
        let o = Options {
            format: format.into(),
            quality: 320,
            level,
            tags: false,
            jpg: false,
        };
        encode(&path, &out, &o, gain, &Value::Null, None).unwrap();
        let (after, p, l) = stats(&out);
        let output = probe(&out);
        let audio = &output["streams"][0];
        let actual = pcm(&out);
        assert_eq!(actual.len(), reference.len());
        let scale = 10f64.powf(gain / 20.);
        let (mut signal, mut error) = (0., 0.);
        for (&a, b) in reference.iter().zip(actual) {
            let x = a as f64 * scale;
            signal += x * x;
            error += (x - b as f64).powi(2);
        }
        let snr = 10. * (signal / error).log10();
        writeln!(
            report,
            "{:?},{gain:.2},{after},{p},{l},{snr:.1},{},{},{},{}",
            o.level,
            duration(&output),
            audio["sample_rate"],
            audio["channels"],
            audio["codec_name"]
        )
        .unwrap();
        assert_eq!(stream["channels"], audio["channels"]);
        assert_eq!(stream["sample_rate"], audio["sample_rate"]);
        assert!((duration(&input) - duration(&output)).abs() < 0.1);
        assert!((after - original - gain).abs() < 0.5 && p < 0.);
    }
}

#[test]
#[ignore = "set STREAMVAULT_QA to a directory containing local WebM audio fixtures"]
fn preset_matrix() {
    let folder = PathBuf::from(std::env::var_os("STREAMVAULT_QA").unwrap());
    let files: Vec<_> = fs::read_dir(folder)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "webm"))
        .collect();
    assert!(!files.is_empty());
    for batch in files.chunks(3) {
        thread::scope(|s| {
            for path in batch {
                s.spawn(move || audit(path.clone(), "mp3"));
            }
        });
    }
}

#[test]
#[ignore = "downloads test videos specified by STREAMVAULT_VIDEO_IDS from YouTube"]
fn live_downloads() {
    let ids = std::env::var("STREAMVAULT_VIDEO_IDS").unwrap();
    let tmp = tempfile::tempdir().unwrap();
    for (index, id) in ids.split(',').enumerate() {
        let (format, level) = match index % 4 {
            0 => ("mp3", Level::Normal),
            1 => ("flac", Level::Apple),
            2 => ("mp4", Level::Loud),
            _ => ("wav", Level::Quiet),
        };
        let o = Options {
            format: format.into(),
            quality: if format == "mp4" { 360 } else { 320 },
            level,
            tags: true,
            jpg: true,
        };
        let metadata = info(id).unwrap();
        let row = collect(ytdlp(id).unwrap(), None, tmp.path(), id, &o).unwrap();
        let file = Path::new(row["path"].as_str().unwrap());
        let (lufs, peak, lra) = stats(file);
        let details = probe(file);
        let seconds = details["format"]["duration"]
            .as_str()
            .unwrap()
            .parse::<f64>()
            .unwrap();
        println!(
            "{id} {format} {seconds:.2}s {lufs} LUFS {peak} dBTP {lra} LU, gain {} warning {}",
            row["gain"], row["warning"]
        );
        assert!((seconds - metadata["duration"].as_f64().unwrap()).abs() < 1.5);
        assert!(file.with_extension("jpg").is_file());
        assert!(lufs.is_finite() && peak < 0.);
        if format == "mp3" {
            let streams = run(
                program("ffprobe")
                    .args(["-v", "error", "-show_streams"])
                    .arg(file),
                None,
            )
            .unwrap();
            assert!(streams.contains("attached_pic=1"));
        }
    }
}
