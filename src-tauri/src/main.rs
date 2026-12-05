#![cfg_attr(all(not(debug_assertions), target_os = "windows"), windows_subsystem = "windows")]

use std::env;
use std::process::{Command as StdCommand, Stdio};
use std::thread;
use std::sync::Mutex;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::fs::OpenOptions;
use std::path::PathBuf;
use serde::{Serialize, Deserialize};
use lazy_static::lazy_static;
use regex::Regex;
use audio_matcher::match_waveform;
use tauri::Manager;

mod audio_matcher;


// ═══════════════════════════════════════════════════════════
// LOGGING GLOBAL
// ═══════════════════════════════════════════════════════════

fn get_log_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    let base = std::env::var("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::current_dir().unwrap_or_default());

    #[cfg(not(target_os = "windows"))]
    let base = std::env::var("HOME")
        .map(|h| PathBuf::from(h).join(".config"))
        .unwrap_or_else(|_| std::env::current_dir().unwrap_or_default());

    let log_dir = base.join("com.eduardosouza.decupagem").join("decupagem-logs");
    let _ = std::fs::create_dir_all(&log_dir);
    log_dir
}

fn write_log(level: &str, msg: &str) {
    let log_dir = get_log_dir();
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    let log_file = log_dir.join(format!("{}.log", today));

    let timestamp = chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f").to_string();
    let line = format!("[{}] [{}] {}\n", timestamp, level, msg);

    let _ = OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_file)
        .and_then(|mut f| f.write_all(line.as_bytes()));
}

fn log_info(msg: &str)  { write_log("INFO", msg); }
fn log_warn(msg: &str)  { write_log("WARN", msg); }
fn log_error(msg: &str) { write_log("ERROR", msg); }

#[tauri::command]
async fn log_frontend(level: String, msg: String) {
    write_log(&level, &msg);
}

// ═══════════════════════════════════════════════════════════
// LOGS — Abrir pasta e Exportar
// ═══════════════════════════════════════════════════════════

#[tauri::command]
fn open_logs_folder() -> Result<(), String> {
    let log_dir = get_log_dir();
    if !log_dir.exists() {
        return Err("Pasta de logs não encontrada".to_string());
    }

    #[cfg(target_os = "windows")]
    {
        let _ = StdCommand::new("explorer")
            .arg(log_dir)
            .spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = StdCommand::new("open")
            .arg(log_dir)
            .spawn();
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = StdCommand::new("xdg-open")
            .arg(log_dir)
            .spawn();
    }

    log_info("open_logs_folder | Pasta de logs aberta");
    Ok(())
}

#[tauri::command]
async fn export_logs() -> Result<String, String> {
    use std::fs::File;
    use zip::write::FileOptions;

    let log_dir = get_log_dir();
    if !log_dir.exists() {
        return Err("Pasta de logs não encontrada".to_string());
    }

    let today = chrono::Local::now().format("%Y-%m-%d_%H%M%S").to_string();
    let export_name = format!("decupagem-logs-{}.zip", today);
    let export_path = log_dir.join(&export_name);

    let file = File::create(&export_path)
        .map_err(|e| format!("Erro ao criar arquivo zip: {}", e))?;
    let mut zip = zip::ZipWriter::new(file);

    let options: FileOptions<'_, ()> = FileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .unix_permissions(0o644);

    let mut entries: Vec<PathBuf> = std::fs::read_dir(&log_dir)
        .map_err(|e| format!("Erro ao ler pasta de logs: {}", e))?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.extension()
                .map(|ext| ext == "log")
                .unwrap_or(false)
        })
        .collect();

    entries.sort();

    for entry in &entries {
        let name = entry.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("unknown.log");
        
        zip.start_file(name, options)
            .map_err(|e| format!("Erro ao iniciar arquivo no zip: {}", e))?;

        let contents = std::fs::read_to_string(entry)
            .map_err(|e| format!("Erro ao ler log {}: {}", name, e))?;
        
        zip.write_all(contents.as_bytes())
            .map_err(|e| format!("Erro ao escrever log no zip: {}", e))?;
    }

    zip.finish()
        .map_err(|e| format!("Erro ao finalizar zip: {}", e))?;

    log_info(&format!("export_logs | Exportado para {}", export_path.display()));
    Ok(export_path.to_string_lossy().to_string())
}

// ═══════════════════════════════════════════════════════════
// TIPOS
// ═══════════════════════════════════════════════════════════

#[derive(Serialize, Deserialize, Clone)]
pub struct WaveformBin {
    pub min: f32,
    pub max: f32,
    pub rms: f32,
}

#[derive(Serialize)]
struct SpawnResult {
    stdout: String,
    stderr: String,
    code: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranscodeJob {
    pub id: String,
    pub input_path: String,
    pub output_path: String,
    pub ffmpeg_args: Vec<String>,
    pub duration: f64,
    pub progress: f32,
    pub status: String,
    pub error: Option<String>,
    pub hardware_used: Option<String>,
    pub pid: Option<u32>,
}

lazy_static! {
      static ref TRANSCODE_JOBS: Mutex<HashMap<String, TranscodeJob>> = Mutex::new(HashMap::new());
      static ref CANCEL_FLAGS: Mutex<HashMap<String, Arc<AtomicBool>>> = Mutex::new(HashMap::new());
}

// ═══════════════════════════════════════════════════════════
// COMANDOS
// ═══════════════════════════════════════════════════════════

#[tauri::command]
async fn generate_waveform(path: String, bins: usize) -> Result<Vec<WaveformBin>, String> {
    log_info(&format!("generate_waveform | path={} | bins={}", path, bins));

    let ffmpeg_path = find_binary("ffmpeg")?;

    #[cfg(target_os = "windows")]
    let output = {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;

        StdCommand::new(&ffmpeg_path)
            .args(["-i", &path, "-vn", "-ac", "1", "-ar", "22050", "-f", "s16le", "-"])
            .creation_flags(CREATE_NO_WINDOW)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .map_err(|e| format!("Erro ao executar ffmpeg: {}", e))?
    };

    #[cfg(not(target_os = "windows"))]
    let output = StdCommand::new(&ffmpeg_path)
        .args(["-i", &path, "-vn", "-ac", "1", "-ar", "22050", "-f", "s16le", "-"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("Erro ao executar ffmpeg: {}", e))?;

    if !output.status.success() {
        let err = format!("ffmpeg falhou: {}", String::from_utf8_lossy(&output.stderr));
        log_error(&format!("generate_waveform ERROR | {}", err));
        return Err(err);
    }
    let samples: Vec<i16> = output.stdout.chunks_exact(2)
        .map(|c| i16::from_le_bytes([c[0], c[1]]))
        .collect();
    if samples.is_empty() {
        let err = "Nenhuma amostra".to_string();
        log_error(&format!("generate_waveform ERROR | {}", err));
        return Err(err);
    }
    let samples_per_bin = (samples.len() as f64 / bins as f64).ceil() as usize;
    let mut result = Vec::with_capacity(bins);
    let max_amp = 32768.0;
    for bin_idx in 0..bins {
        let start = bin_idx * samples_per_bin;
        let end = (start + samples_per_bin).min(samples.len());
        if start >= end {
            result.push(WaveformBin { min: 0.0, max: 0.0, rms: 0.0 });
            continue;
        }
        let mut min_sample = i16::MAX;
        let mut max_sample = i16::MIN;
        let mut sum_sq = 0.0;
        for &s in &samples[start..end] {
            if s < min_sample { min_sample = s; }
            if s > max_sample { max_sample = s; }
            sum_sq += (s as f64) * (s as f64);
        }
        let count = (end - start) as f64;
        let rms_val = (sum_sq / count).sqrt();
        result.push(WaveformBin {
            min: min_sample as f32 / max_amp,
            max: max_sample as f32 / max_amp,
            rms: rms_val as f32 / max_amp,
        });
    }
    log_info(&format!("generate_waveform SUCCESS | path={} | bins={}", path, bins));
    Ok(result)
}

#[tauri::command]
async fn spawn_process(name: String, args: Vec<String>) -> Result<SpawnResult, String> {
    log_info(&format!("spawn_process | name={} | args={:?}", name, args));

    let binary_path = find_binary(&name)?;

    #[cfg(target_os = "windows")]
    let output = {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;

        StdCommand::new(&binary_path)
            .args(&args)
            .creation_flags(CREATE_NO_WINDOW)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .map_err(|e| e.to_string())?
    };

    #[cfg(not(target_os = "windows"))]
    let output = StdCommand::new(&binary_path)
        .args(&args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| e.to_string())?;

    let code = output.status.code().unwrap_or(-1);
    if code != 0 {
        log_warn(&format!("spawn_process WARN | name={} | code={}", name, code));
    } else {
        log_info(&format!("spawn_process SUCCESS | name={} | code=0", name));
    }

    Ok(SpawnResult {
        stdout: String::from_utf8_lossy(&output.stdout).to_string(),
        stderr: String::from_utf8_lossy(&output.stderr).to_string(),
        code,
    })
}

#[tauri::command]
async fn spawn_stream(
    window: tauri::Window,
    name: String,
    args: Vec<String>,
) -> Result<u32, String> {
    log_info(&format!("spawn_stream | name={} | args={:?}", name, args));

    let binary_path = find_binary(&name)?;

    #[cfg(target_os = "windows")]
    let mut child = {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;

        StdCommand::new(&binary_path)
            .args(&args)
            .creation_flags(CREATE_NO_WINDOW)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("Failed to spawn: {}", e))?
    };

    #[cfg(not(target_os = "windows"))]
    let mut child = StdCommand::new(&binary_path)
        .args(&args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Failed to spawn: {}", e))?;

    let pid = child.id();

    let stdout = child.stdout.take().ok_or("Failed to capture stdout")?;
    let window_stdout = window.clone();
    thread::spawn(move || {
        use std::io::{BufReader, Read};
        let mut reader = BufReader::with_capacity(65536, stdout);
        let mut buffer = vec![0u8; 65536];
        loop {
            match reader.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => {
                    let chunk = buffer[..n].to_vec();
                    if window_stdout.emit("proxy-chunk", chunk).is_err() {
                        break;
                    }
                }
                Err(e) => {
                    let _ = window_stdout.emit("proxy-stream-error", format!("stdout read error: {}", e));
                    break;
                }
            }
        }
    });

    let stderr = child.stderr.take();
    let window_stderr = window.clone();
    if let Some(stderr) = stderr {
        thread::spawn(move || {
            use std::io::{BufRead, BufReader};
            let reader = BufReader::new(stderr);
            for line in reader.lines().flatten() {
                if !line.trim().is_empty() {
                    let _ = window_stderr.emit("proxy-stderr", line);
                }
            }
        });
    }

    let window_wait = window.clone();
    thread::spawn(move || {
        match child.wait() {
            Ok(status) if status.success() => {
                let _ = window_wait.emit("proxy-stream-end", pid);
            }
            Ok(status) => {
                let code = status.code().unwrap_or(-1);
                let _ = window_wait.emit("proxy-stream-error", format!("ffmpeg exited with code {}", code));
            }
            Err(e) => {
                let _ = window_wait.emit("proxy-stream-error", format!("wait error: {}", e));
            }
        }
    });

    log_info(&format!("spawn_stream SUCCESS | pid={}", pid));
    Ok(pid)
}

#[tauri::command]
async fn kill_process(pid: u32) -> Result<(), String> {
    log_warn(&format!("kill_process | pid={}", pid));
    #[cfg(target_os = "windows")]
    {
        let _ = StdCommand::new("taskkill")
            .args(&["/PID", &pid.to_string(), "/F", "/T"])
            .output();
    }
    #[cfg(not(target_os = "windows"))]
    {
        // mata também os filhos (equivalente ao taskkill /T)
        let _ = StdCommand::new("pkill")
            .args(&["-9", "-P", &pid.to_string()])
            .output();
        let _ = StdCommand::new("kill")
            .args(&["-9", &pid.to_string()])
            .output();
    }
    Ok(())
}

fn get_project_dir() -> std::path::PathBuf {
    let exe_dir = env::current_exe()
        .unwrap_or_default()
        .parent()
        .unwrap_or(std::path::Path::new("."))
        .to_path_buf();

    if exe_dir.file_name().map(|f| f == "debug" || f == "release").unwrap_or(false) {
        if let Some(target) = exe_dir.parent() {
            if let Some(project) = target.parent() {
                return project.to_path_buf();
            }
        }
    }
    exe_dir
}

fn find_binary(name: &str) -> Result<String, String> {
    let exe_dir = env::current_exe()
        .map_err(|e| e.to_string())?
        .parent()
        .ok_or("não encontrou pasta do executável")?
        .to_path_buf();
    let project_dir = get_project_dir();

    let candidates = [
        exe_dir.join("binaries").join(format!("{}.exe", name)),
        exe_dir.join("binaries").join(format!("{}-x86_64-pc-windows-msvc.exe", name)),
        exe_dir.join("binaries").join(name),
        exe_dir.join(format!("{}.exe", name)),
        exe_dir.join(format!("{}-x86_64-pc-windows-msvc.exe", name)),
        exe_dir.join(name),
        project_dir.join("binaries").join(format!("{}.exe", name)),
        project_dir.join("binaries").join(format!("{}-x86_64-pc-windows-msvc.exe", name)),
        project_dir.join("binaries").join(name),
        project_dir.join("src-tauri").join("binaries").join(format!("{}.exe", name)),
        project_dir.join("src-tauri").join("binaries").join(format!("{}-x86_64-pc-windows-msvc.exe", name)),
        project_dir.join("src-tauri").join("binaries").join(name),
        // macOS (dev): sidecars com sufixo do target
        exe_dir.join(format!("{}-aarch64-apple-darwin", name)),
        exe_dir.join(format!("{}-x86_64-apple-darwin", name)),
        project_dir.join("src-tauri").join("binaries").join(format!("{}-aarch64-apple-darwin", name)),
        project_dir.join("src-tauri").join("binaries").join(format!("{}-x86_64-apple-darwin", name)),
    ];

    for candidate in &candidates {
        if candidate.exists() {
            return Ok(candidate.to_str().unwrap().to_string());
        }
    }

    let err = format!("Binário não encontrado: {}. Certifique-se de que está na pasta binaries/.", name);
    log_error(&err);
    Err(err)
}

#[tauri::command]
fn get_tessdata_dir() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let exe_dir = exe.parent().ok_or("sem pasta do exe")?;

    let release_path = exe_dir.join("tessdata");
    if release_path.exists() {
        return Ok(release_path.to_string_lossy().to_string());
    }

    let dev_path = exe_dir
        .join("..")
        .join("..")
        .join("..")
        .join("src-tauri")
        .join("tessdata");
    if dev_path.exists() {
        return Ok(dev_path.canonicalize().unwrap_or(dev_path).to_string_lossy().to_string());
    }

    Err("pasta tessdata não encontrada".to_string())
}

// ═══════════════════════════════════════════════════════════
// FILA DE TRANSCODIFICAÇÃO
// ═══════════════════════════════════════════════════════════

#[tauri::command]
async fn transcode_video(
    window: tauri::Window,
    job_id: String,
    input_path: String,
    output_path: String,
    ffmpeg_args: Vec<String>,
    duration: f64,
) -> Result<(), String> {
    log_info(&format!("transcode_video START | job={} | input={} | output={} | duration={}",
        job_id, input_path, output_path, duration));

    let ffmpeg_path = find_binary("ffmpeg")?;
    
    // Cria a flag de cancelamento ANTES de qualquer coisa
    let cancel_flag = create_cancel_flag(job_id.clone());

    {
        let mut jobs = TRANSCODE_JOBS.lock().unwrap();
        jobs.insert(job_id.clone(), TranscodeJob {
            id: job_id.clone(),
            input_path: input_path.clone(),
            output_path: output_path.clone(),
            ffmpeg_args: ffmpeg_args.clone(),
            duration,
            progress: 0.0,
            status: "processing".to_string(),
            error: None,
            hardware_used: None,
            pid: None,
        });
    }

    let (tx, rx) = std::sync::mpsc::channel::<Result<(), String>>();

    std::thread::spawn(move || {
        let result = run_transcode_blocking(
            window.clone(),
            job_id.clone(),
            input_path,
            output_path,
            ffmpeg_args,
            duration,
            ffmpeg_path,
            cancel_flag.clone(),
        );
        remove_cancel_flag(&job_id);
        let _ = tx.send(result);
    });

    rx.recv().map_err(|e| format!("Thread transcode falhou: {}", e))?
}

fn run_transcode_blocking(
    window: tauri::Window,
    job_id: String,
    _input_path: String,
    output_path: String,
    ffmpeg_args: Vec<String>,
    duration: f64,
    ffmpeg_path: String,
    cancel_flag: Arc<AtomicBool>,
) -> Result<(), String> {
    log_info(&format!("run_transcode_blocking START | job={}", job_id));

    // 1. CANCELAMENTO ANTES DE SPAWN
    if cancel_flag.load(Ordering::Relaxed) {
        log_warn(&format!("run_transcode_blocking CANCELLED before spawn | job={}", job_id));
        let _ = window.emit("transcode:cancelled", serde_json::json!({
            "jobId": job_id,
            "outputPath": output_path,
        }));
        let _ = std::fs::remove_file(&output_path);
        return Err("Cancelado pelo usuário".to_string());
    }

    #[cfg(target_os = "windows")]
    let mut child = {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        StdCommand::new(&ffmpeg_path)
            .args(&ffmpeg_args)
            .creation_flags(CREATE_NO_WINDOW)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("Failed to spawn: {}", e))?
    };

    #[cfg(not(target_os = "windows"))]
    let mut child = StdCommand::new(&ffmpeg_path)
        .args(&ffmpeg_args)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Failed to spawn: {}", e))?;

    let pid = child.id();

    {
        let mut jobs = TRANSCODE_JOBS.lock().unwrap();
        if let Some(job) = jobs.get_mut(&job_id) {
            job.pid = Some(pid);
        }
    }

    // 2. CANCELAMENTO IMEDIATAMENTE APÓS SPAWN
    if cancel_flag.load(Ordering::Relaxed) {
        log_warn(&format!("run_transcode_blocking CANCELLED after spawn | job={} | pid={}", job_id, pid));
        let _ = child.kill();
        let _ = child.wait();
        kill_pid(pid);
        let _ = window.emit("transcode:cancelled", serde_json::json!({
            "jobId": job_id,
            "outputPath": output_path,
        }));
        let _ = std::fs::remove_file(&output_path);
        return Err("Cancelado pelo usuário".to_string());
    }

    let stderr = child.stderr.take().ok_or("No stderr")?;

    let job_id_progress = job_id.clone();
    let window_progress = window.clone();
    let cancel_flag_stderr = cancel_flag.clone();
    thread::spawn(move || {
        let reader = BufReader::new(stderr);
        let time_regex = Regex::new(r"time=(\d{2}):(\d{2}):(\d{2}\.\d{2})").unwrap();

        for line_result in reader.lines() {
            if cancel_flag_stderr.load(Ordering::Relaxed) {
                break; // Sai cedo se cancelado, evita bloquear leitura
            }
            
            if let Ok(line) = line_result {
                if let Some(caps) = time_regex.captures(&line) {
                    let h: f64 = caps[1].parse().unwrap_or(0.0);
                    let m: f64 = caps[2].parse().unwrap_or(0.0);
                    let s: f64 = caps[3].parse().unwrap_or(0.0);
                    let current_time = h * 3600.0 + m * 60.0 + s;

                    let progress = if duration > 0.0 {
                        ((current_time / duration) * 100.0).min(99.9) as f32
                    } else {
                        0.0
                    };

                    {
                        let mut jobs = TRANSCODE_JOBS.lock().unwrap();
                        if let Some(job) = jobs.get_mut(&job_id_progress) {
                            job.progress = progress;
                        }
                    }

                    let _ = window_progress.emit("transcode:progress", serde_json::json!({
                        "jobId": job_id_progress,
                        "progress": progress,
                        "timeProcessed": current_time,
                        "duration": duration
                    }));
                }
            }
        }
    });

    let status = loop {
        match child.try_wait().map_err(|e| e.to_string())? {
            Some(status) => break status,
            None => {
                std::thread::sleep(std::time::Duration::from_millis(500));

                // 3. CANCELAMENTO NO MEIO DA EXECUÇÃO
                if cancel_flag.load(Ordering::Relaxed) {
                    log_warn(&format!("run_transcode_blocking CANCELLED in loop | job={} | pid={}", job_id, pid));
                    let _ = child.kill();
                    let _ = child.wait();
                    kill_pid(pid);
                    
                    let _ = window.emit("transcode:cancelled", serde_json::json!({
                        "jobId": job_id,
                        "outputPath": output_path,
                    }));
                    let _ = std::fs::remove_file(&output_path);
                    
                    {
                        let mut jobs = TRANSCODE_JOBS.lock().unwrap();
                        if let Some(job) = jobs.get_mut(&job_id) {
                            job.pid = None;
                        }
                    }
                    return Err("Cancelado pelo usuário".to_string());
                }
            }
        }
    };

    let _ = child.wait();

    // 4. CANCELAMENTO APÓS TÉRMINO (evita race condition final)
    if cancel_flag.load(Ordering::Relaxed) {
        let _ = window.emit("transcode:cancelled", serde_json::json!({
            "jobId": job_id,
            "outputPath": output_path,
        }));
        let _ = std::fs::remove_file(&output_path);
        return Err("Cancelado pelo usuário".to_string());
    }

    let output_exists = std::fs::metadata(&output_path)
        .map(|m| m.is_file() && m.len() > 1024)
        .unwrap_or(false);

    if status.success() && output_exists {
        let hardware = ffmpeg_args.iter()
            .position(|a| a == "-c:v")
            .and_then(|idx| ffmpeg_args.get(idx + 1))
            .map(|s| s.to_string());

        {
            let mut jobs = TRANSCODE_JOBS.lock().unwrap();
            if let Some(job) = jobs.get_mut(&job_id) {
                job.status = "completed".to_string();
                job.progress = 100.0;
                job.hardware_used = hardware.clone();
            }
        }

        let hw_str = hardware.as_deref().unwrap_or("unknown");

        let _ = window.emit("transcode:completed", serde_json::json!({
            "jobId": job_id,
            "outputPath": output_path,
            "hardware": hw_str
        }));

        log_info(&format!("run_transcode_blocking SUCCESS | job={} | hw={}", job_id, hw_str));
        Ok(())
    } else {
        let mut error_msg = format!("ffmpeg exited with code {}", status.code().unwrap_or(-1));
        if !output_exists && status.success() {
            error_msg = "ffmpeg retornou sucesso mas não criou o arquivo de saída".to_string();
        }

        {
            let mut jobs = TRANSCODE_JOBS.lock().unwrap();
            if let Some(job) = jobs.get_mut(&job_id) {
                job.status = "error".to_string();
                job.error = Some(error_msg.clone());
            }
        }

        let _ = window.emit("transcode:error", serde_json::json!({
            "jobId": job_id,
            "error": error_msg
        }));

        log_error(&format!("run_transcode_blocking ERROR | job={} | msg={}", job_id, error_msg));
        Err(error_msg)
    }
}

#[tauri::command]
async fn cancel_job(job_id: String) -> Result<(), String> {
    log_warn(&format!("cancel_job | job={}", job_id));

    // 1. Sinaliza cancelamento atômico (captura mesmo antes do spawn)
    let flag = get_cancel_flag(&job_id);
    if let Some(flag) = &flag {
        flag.store(true, Ordering::Relaxed);
    }

    // 2. Mata via PID se o processo já estiver rodando
    let pid = {
        let mut jobs = TRANSCODE_JOBS.lock().unwrap();
        if let Some(job) = jobs.get_mut(&job_id) {
            job.status = "cancelled".to_string();
            job.progress = 0.0;
            job.pid
        } else {
            None
        }
    };

    if let Some(pid) = pid {
        kill_pid(pid);
    }

    // Se não achou flag nem PID, o job já terminou ou nunca iniciou.
    // A thread de transcode, se existir, verifica a flag e aborta.
    Ok(())
}

fn create_cancel_flag(job_id: String) -> Arc<AtomicBool> {
    let flag = Arc::new(AtomicBool::new(false));
    CANCEL_FLAGS.lock().unwrap().insert(job_id, flag.clone());
    flag
}

fn remove_cancel_flag(job_id: &str) {
    CANCEL_FLAGS.lock().unwrap().remove(job_id);
}

fn get_cancel_flag(job_id: &str) -> Option<Arc<AtomicBool>> {
    CANCEL_FLAGS.lock().unwrap().get(job_id).cloned()
}

fn kill_pid(pid: u32) {
    #[cfg(target_os = "windows")]
    {
        let _ = StdCommand::new("taskkill")
            .args(&["/PID", &pid.to_string(), "/F", "/T"])
            .output();
    }
    #[cfg(not(target_os = "windows"))]
    {
        // mata também os filhos (equivalente ao taskkill /T)
        let _ = StdCommand::new("pkill")
            .args(&["-9", "-P", &pid.to_string()])
            .output();
        let _ = StdCommand::new("kill")
            .args(&["-9", &pid.to_string()])
            .output();
    }
}

// ═══════════════════════════════════════════════════════════
// BLOQUEIO DE ATALHOS DO NAVEGADOR
// ═══════════════════════════════════════════════════════════

fn setup_browser_shortcut_blockers(window: &tauri::Window) {
    // Injeta script que intercepta e bloqueia atalhos do navegador
    let js = r#"
    (function() {
        const blockedShortcuts = [
            { ctrl: true, key: 'f' },      // Ctrl+F (Find)
            { ctrl: true, key: 'g' },      // Ctrl+G (Find next)
            { ctrl: true, key: 'p' },      // Ctrl+P (Print)
            { ctrl: true, key: 's' },      // Ctrl+S (Save)
            { ctrl: true, key: 'o' },      // Ctrl+O (Open)
            { ctrl: true, key: 'u' },      // Ctrl+U (View source)
            { ctrl: true, key: 'j' },      // Ctrl+J (Downloads)
            { ctrl: true, key: 'h' },      // Ctrl+H (History)
            { ctrl: true, key: 'd' },      // Ctrl+D (Bookmark)
            { ctrl: true, key: 'r' },      // Ctrl+R (Reload)
            { ctrl: true, key: 't' },      // Ctrl+T (New tab)
            { ctrl: true, key: 'n' },      // Ctrl+N (New window)
            { ctrl: true, shift: true, key: 'i' }, // Ctrl+Shift+I (DevTools)
            { ctrl: true, shift: true, key: 'j' }, // Ctrl+Shift+J (Console)
            { f12: true },                 // F12 (DevTools)
        ];

        function matchesShortcut(e, shortcut) {
            if (shortcut.f12 && e.key === 'F12') return true;
            const ctrlMatch = !!shortcut.ctrl === e.ctrlKey;
            const shiftMatch = !!shortcut.shift === e.shiftKey;
            const altMatch = !!shortcut.alt === e.altKey;
            const keyMatch = shortcut.key === e.key.toLowerCase();
            return ctrlMatch && shiftMatch && altMatch && keyMatch;
        }

        document.addEventListener('keydown', function(e) {
            for (const shortcut of blockedShortcuts) {
                if (matchesShortcut(e, shortcut)) {
                    e.preventDefault();
                    e.stopPropagation();
                    console.log('[Shortcut Blocked]', e.key, 'with modifiers');
                    return;
                }
            }
        }, true);

        // Também bloqueia o menu de contexto padrão (botão direito) se desejado
        // document.addEventListener('contextmenu', e => e.preventDefault(), true);
    })();
    "#;

    let _ = window.eval(js);
}

// ═══════════════════════════════════════════════════════════
// ABRIR VÍDEO POR LINK (download via curl)
// ═══════════════════════════════════════════════════════════

#[derive(Clone, Serialize)]
struct UrlDownloadProgress {
    job_id: String,
    percent: f64,
}

/// Nome de arquivo seguro a partir da URL (último trecho do caminho, sem query).
fn filename_from_url(url: &str) -> String {
    let no_query = url.split(|c: char| c == '?' || c == '#').next().unwrap_or("");
    let last = no_query.trim_end_matches('/').rsplit('/').next().unwrap_or("");
    let mut name: String = last
        .chars()
        .map(|c: char| if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' { c } else { '_' })
        .collect();
    if name.is_empty() || name.starts_with('.') {
        name = format!("video-{}", chrono::Local::now().format("%Y%m%d-%H%M%S"));
    }
    if !name.contains('.') {
        name.push_str(".mp4");
    }
    name
}

fn url_download_dir() -> PathBuf {
    let base = tauri::api::path::download_dir()
        .or_else(tauri::api::path::home_dir)
        .unwrap_or_else(std::env::temp_dir);
    base.join("Decupagem")
}

#[tauri::command]
async fn download_url(window: tauri::Window, job_id: String, url: String) -> Result<String, String> {
    let lower = url.to_lowercase();
    if !(lower.starts_with("https://") || lower.starts_with("http://")) {
        return Err("O link precisa começar com http:// ou https://".to_string());
    }

    let dir = url_download_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("Não consegui criar {}: {}", dir.display(), e))?;
    let dest = dir.join(filename_from_url(&url));

    // Já baixado antes (mesmo nome, arquivo completo) → reaproveita
    if let Ok(meta) = std::fs::metadata(&dest) {
        if meta.len() > 0 {
            log_info(&format!("download_url | reaproveitando {}", dest.display()));
            return Ok(dest.to_string_lossy().to_string());
        }
    }

    let part = dest.with_extension(format!(
        "{}.part",
        dest.extension().and_then(|e| e.to_str()).unwrap_or("mp4")
    ));
    log_info(&format!("download_url | job={} destino={}", job_id, dest.display()));

    let flag = create_cancel_flag(job_id.clone());
    let jid = job_id.clone();
    let part_c = part.clone();
    let dest_c = dest.clone();

    let result = tauri::async_runtime::spawn_blocking(move || -> Result<(), String> {
        let mut cmd = StdCommand::new("curl");
        cmd.args(["-L", "--fail", "--retry", "3", "-#", "-o"])
            .arg(&part_c)
            .arg(&url)
            .stdout(Stdio::null())
            .stderr(Stdio::piped());

        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x08000000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd.spawn().map_err(|e| format!("Não consegui iniciar o curl: {}", e))?;
        let stderr = child.stderr.take();

        // Lê o progresso do curl (-#) em outra thread: "####   42.3%"
        let w = window.clone();
        let jid_r = jid.clone();
        let reader = thread::spawn(move || {
            let mut last_err = String::new();
            if let Some(mut err) = stderr {
                use std::io::Read;
                let re = Regex::new(r"(\d{1,3}(?:[.,]\d)?)%").unwrap();
                let mut buf = [0u8; 4096];
                let mut acc = String::new();
                let mut last_pct = -1.0_f64;
                loop {
                    match err.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            acc.push_str(&String::from_utf8_lossy(&buf[..n]));
                            if let Some(c) = re.captures_iter(&acc).last() {
                                if let Ok(p) = c[1].replace(',', ".").parse::<f64>() {
                                    if (p - last_pct).abs() >= 0.5 || p >= 100.0 {
                                        last_pct = p;
                                        let _ = w.emit("url-download-progress", UrlDownloadProgress { job_id: jid_r.clone(), percent: p });
                                    }
                                }
                            }
                            if acc.len() > 8192 {
                                let mut cut = acc.len() - 512;
                                while !acc.is_char_boundary(cut) { cut += 1; }
                                acc = acc[cut..].to_string();
                            }
                        }
                    }
                }
                last_err = acc.lines().filter(|l| l.contains("curl:")).last().unwrap_or("").to_string();
            }
            last_err
        });

        loop {
            if flag.load(Ordering::Relaxed) {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                let _ = std::fs::remove_file(&part_c);
                return Err("cancelado".to_string());
            }
            match child.try_wait() {
                Ok(Some(status)) => {
                    let err_line = reader.join().unwrap_or_default();
                    if !status.success() {
                        let _ = std::fs::remove_file(&part_c);
                        let msg = if err_line.contains("403") {
                            "Acesso negado (403). O link pode ter expirado — gere um novo.".to_string()
                        } else if err_line.is_empty() {
                            format!("Falha no download (código {:?}).", status.code())
                        } else {
                            err_line.trim_start_matches(|c: char| c == '#' || c == ' ').to_string()
                        };
                        return Err(msg);
                    }
                    std::fs::rename(&part_c, &dest_c).map_err(|e| e.to_string())?;
                    return Ok(());
                }
                Ok(None) => thread::sleep(std::time::Duration::from_millis(200)),
                Err(e) => return Err(e.to_string()),
            }
        }
    })
    .await
    .map_err(|e| e.to_string())?;

    remove_cancel_flag(&job_id);
    match result {
        Ok(()) => {
            log_info(&format!("download_url | concluído {}", dest.display()));
            Ok(dest.to_string_lossy().to_string())
        }
        Err(e) => {
            log_warn(&format!("download_url | job={} erro={}", job_id, e));
            Err(e)
        }
    }
}

// ═══════════════════════════════════════════════════════════
// SERVIDOR LOCAL DE MÍDIA (streaming com Range)
// O protocolo asset:// do Tauri 1 lê o arquivo inteiro para a memória
// quando o player não manda Range — vídeos grandes (>~1 GB) falham no
// macOS. Este servidor em 127.0.0.1 entrega só os trechos pedidos.
// ═══════════════════════════════════════════════════════════

lazy_static! {
    static ref MEDIA_FILES: Mutex<HashMap<String, PathBuf>> = Mutex::new(HashMap::new());
    static ref MEDIA_PORT: Mutex<Option<u16>> = Mutex::new(None);
}

fn media_mime(path: &std::path::Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref() {
        Some("mp4") | Some("m4v") => "video/mp4",
        Some("mov") => "video/quicktime",
        Some("webm") => "video/webm",
        Some("mkv") => "video/x-matroska",
        Some("mp3") => "audio/mpeg",
        Some("m4a") | Some("aac") => "audio/mp4",
        Some("wav") => "audio/wav",
        Some("flac") => "audio/flac",
        Some("ogg") | Some("opus") => "audio/ogg",
        _ => "application/octet-stream",
    }
}

fn handle_media_conn(mut stream: std::net::TcpStream) {
    use std::io::{Read, Seek, SeekFrom};
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(30)));

    // Lê cabeçalhos (até \r\n\r\n)
    let mut head = Vec::with_capacity(2048);
    let mut b = [0u8; 1024];
    loop {
        match stream.read(&mut b) {
            Ok(0) | Err(_) => return,
            Ok(n) => {
                head.extend_from_slice(&b[..n]);
                if head.windows(4).any(|w| w == b"\r\n\r\n") || head.len() > 32 * 1024 {
                    break;
                }
            }
        }
    }
    let head = String::from_utf8_lossy(&head).to_string();
    let mut lines = head.split("\r\n");
    let req = lines.next().unwrap_or("");
    let mut parts = req.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let target = parts.next().unwrap_or("").to_string();
    let mut range: Option<String> = None;
    for l in lines {
        if let Some((k, v)) = l.split_once(':') {
            if k.trim().eq_ignore_ascii_case("range") {
                range = Some(v.trim().to_string());
            }
        }
    }

    let send = |s: &mut std::net::TcpStream, status: &str| {
        let _ = s.write_all(format!(
            "HTTP/1.1 {}\r\nContent-Length: 0\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n",
            status
        ).as_bytes());
    };

    if method == "OPTIONS" {
        let _ = stream.write_all(b"HTTP/1.1 204 No Content\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Headers: Range\r\nAccess-Control-Allow-Methods: GET, HEAD\r\nConnection: close\r\n\r\n");
        return;
    }
    if method != "GET" && method != "HEAD" {
        send(&mut stream, "405 Method Not Allowed");
        return;
    }

    let token = target.trim_start_matches("/m/").split(|c: char| c == '/' || c == '?').next().unwrap_or("").to_string();
    let path = match MEDIA_FILES.lock().unwrap().get(&token).cloned() {
        Some(p) => p,
        None => { send(&mut stream, "404 Not Found"); return; }
    };
    let mut file = match std::fs::File::open(&path) {
        Ok(f) => f,
        Err(_) => { send(&mut stream, "404 Not Found"); return; }
    };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    if len == 0 { send(&mut stream, "404 Not Found"); return; }

    // Range: bytes=a-b | bytes=a- | bytes=-n
    let (mut start, mut end, partial) = (0u64, len - 1, range.is_some());
    if let Some(r) = range.as_deref().and_then(|r| r.strip_prefix("bytes=")) {
        let first = r.split(',').next().unwrap_or("").trim();
        if let Some((a, z)) = first.split_once('-') {
            let (a, z) = (a.trim(), z.trim());
            if a.is_empty() {
                if let Ok(n) = z.parse::<u64>() { start = len.saturating_sub(n); }
            } else {
                start = a.parse::<u64>().unwrap_or(0);
                if !z.is_empty() { end = z.parse::<u64>().unwrap_or(len - 1).min(len - 1); }
            }
        }
        if start > end || start >= len {
            let _ = stream.write_all(format!(
                "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{}\r\nAccess-Control-Allow-Origin: *\r\nContent-Length: 0\r\nConnection: close\r\n\r\n", len
            ).as_bytes());
            return;
        }
    }
    let count = end - start + 1;
    let status = if partial { "206 Partial Content" } else { "200 OK" };
    let mut hdr = format!(
        "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Expose-Headers: Content-Range, Content-Length, Accept-Ranges\r\nCache-Control: no-cache\r\nConnection: close\r\n",
        status, media_mime(&path), count
    );
    if partial {
        hdr.push_str(&format!("Content-Range: bytes {}-{}/{}\r\n", start, end, len));
    }
    hdr.push_str("\r\n");
    if stream.write_all(hdr.as_bytes()).is_err() || method == "HEAD" {
        return;
    }
    if file.seek(SeekFrom::Start(start)).is_err() { return; }
    let _ = std::io::copy(&mut file.take(count), &mut stream);
}

fn ensure_media_server() -> Result<u16, String> {
    let mut port = MEDIA_PORT.lock().unwrap();
    if let Some(p) = *port { return Ok(p); }
    let listener = std::net::TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
    let p = listener.local_addr().map_err(|e| e.to_string())?.port();
    thread::spawn(move || {
        for conn in listener.incoming() {
            if let Ok(s) = conn {
                thread::spawn(move || handle_media_conn(s));
            }
        }
    });
    log_info(&format!("media_server | ouvindo em 127.0.0.1:{}", p));
    *port = Some(p);
    Ok(p)
}

/// Registra um arquivo local e devolve uma URL http://127.0.0.1 para o <video>.
#[tauri::command]
fn media_url(path: String) -> Result<String, String> {
    let pb = PathBuf::from(&path);
    if !pb.is_file() {
        return Err(format!("Arquivo não encontrado: {}", path));
    }
    let port = ensure_media_server()?;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let token = format!("{:x}{:x}", nanos, std::process::id());
    // Nome do arquivo no fim da URL (só para exibição/diagnóstico)
    let name: String = pb
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("media.mp4")
        .chars()
        .map(|c: char| if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' { c } else { '_' })
        .collect();
    MEDIA_FILES.lock().unwrap().insert(token.clone(), pb);
    Ok(format!("http://127.0.0.1:{}/m/{}/{}", port, token, name))
}

// ═══════════════════════════════════════════════════════════
// AO FECHAR: oferecer apagar vídeos baixados por link
// ═══════════════════════════════════════════════════════════

lazy_static! {
    static ref ALLOW_CLOSE: AtomicBool = AtomicBool::new(false);
    static ref LAST_CLOSE_ASK: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    static ref VIDEO_OPEN: AtomicBool = AtomicBool::new(false);
}

/// O frontend avisa se há vídeo aberto (pode ter anotações não salvas).
#[tauri::command]
fn set_video_open(open: bool) {
    VIDEO_OPEN.store(open, Ordering::Relaxed);
}

#[derive(Clone, Serialize)]
struct DownloadedVideo {
    path: String,
    name: String,
    size: u64,
}

fn downloaded_videos() -> Vec<DownloadedVideo> {
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir(url_download_dir()) {
        for e in rd.flatten() {
            let p = e.path();
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("").to_string();
            if !p.is_file() || name.starts_with('.') {
                continue;
            }
            let size = e.metadata().map(|m| m.len()).unwrap_or(0);
            out.push(DownloadedVideo { path: p.to_string_lossy().to_string(), name, size });
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

#[tauri::command]
fn list_downloaded_videos() -> Vec<DownloadedVideo> {
    downloaded_videos()
}

/// Apaga os arquivos escolhidos (só dentro de Downloads/Decupagem) e encerra o app.
#[tauri::command]
fn finish_close(app: tauri::AppHandle, delete_paths: Vec<String>) -> Result<(), String> {
    let dir = url_download_dir().canonicalize().unwrap_or_else(|_| url_download_dir());
    for p in delete_paths {
        let pb = PathBuf::from(&p);
        let ok = pb
            .canonicalize()
            .ok()
            .and_then(|c| c.parent().map(|par| par == dir.as_path()))
            .unwrap_or(false);
        if !ok {
            log_warn(&format!("finish_close | ignorado (fora da pasta): {}", p));
            continue;
        }
        match std::fs::remove_file(&pb) {
            Ok(_) => log_info(&format!("finish_close | apagado {}", p)),
            Err(e) => log_warn(&format!("finish_close | erro ao apagar {}: {}", p, e)),
        }
    }
    ALLOW_CLOSE.store(true, Ordering::Relaxed);
    app.exit(0);
    Ok(())
}

/// true = pode fechar já; false = perguntamos ao usuário (evento enviado ao frontend)
fn ask_before_close(window: &tauri::Window) -> bool {
    if ALLOW_CLOSE.load(Ordering::Relaxed)
        || (!VIDEO_OPEN.load(Ordering::Relaxed) && downloaded_videos().is_empty())
    {
        return true;
    }
    // Segurança: segundo pedido de fechar em menos de 3 s fecha direto
    // (evita o app ficar preso se a janela de pergunta não abrir).
    {
        let mut last = LAST_CLOSE_ASK.lock().unwrap();
        let now = std::time::Instant::now();
        if let Some(t) = *last {
            if now.duration_since(t) < std::time::Duration::from_secs(3) {
                return true;
            }
        }
        *last = Some(now);
    }
    window.emit("app-close-requested", ()).is_err()
}

fn main() {
    // Captura panics e loga no arquivo
    std::panic::set_hook(Box::new(|info| {
        let msg = format!("PANIC: {}", info);
        log_error(&msg);
    }));

    let builder = tauri::Builder::default();

    // macOS: menu padrão do sistema (Editar → Copiar/Colar, Cmd+Q etc.).
    // Sem ele, Cmd+V não funciona nos campos de texto do WebView.
    #[cfg(target_os = "macos")]
    let builder = {
        use tauri::{CustomMenuItem, Menu, MenuItem, Submenu};
        let app_menu = Menu::new()
            .add_native_item(MenuItem::About("Decupagem".into(), Default::default()))
            .add_native_item(MenuItem::Separator)
            .add_native_item(MenuItem::Hide)
            .add_native_item(MenuItem::HideOthers)
            .add_native_item(MenuItem::ShowAll)
            .add_native_item(MenuItem::Separator)
            .add_item(CustomMenuItem::new("quit", "Sair do Decupagem").accelerator("CmdOrCtrl+Q"));
        let edit_menu = Menu::new()
            .add_native_item(MenuItem::Undo)
            .add_native_item(MenuItem::Redo)
            .add_native_item(MenuItem::Separator)
            .add_native_item(MenuItem::Cut)
            .add_native_item(MenuItem::Copy)
            .add_native_item(MenuItem::Paste)
            .add_native_item(MenuItem::SelectAll);
        let window_menu = Menu::new()
            .add_native_item(MenuItem::Minimize)
            .add_native_item(MenuItem::Zoom);
        builder
            .menu(
                Menu::new()
                    .add_submenu(Submenu::new("Decupagem", app_menu))
                    .add_submenu(Submenu::new("Editar", edit_menu))
                    .add_submenu(Submenu::new("Janela", window_menu)),
            )
            .on_menu_event(|event| {
                if event.menu_item_id() == "quit" {
                    let w = event.window();
                    if ask_before_close(w) {
                        w.app_handle().exit(0);
                    }
                }
            })
    };

    builder
        .setup(|app| {
            // Aplica o bloqueio de atalhos em TODAS as janelas
            for window in app.windows().values() {
                setup_browser_shortcut_blockers(window);
            }
            Ok(())
        })
        .on_window_event(|event| match event.event() {
            // Reaplica quando uma nova janela é criada ou focada
            tauri::WindowEvent::Focused(true) => setup_browser_shortcut_blockers(event.window()),
            // Ao fechar: se houver vídeos baixados por link, pergunta antes
            tauri::WindowEvent::CloseRequested { api, .. } => {
                if !ask_before_close(event.window()) {
                    api.prevent_close();
                }
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            generate_waveform,
            match_waveform,
            get_tessdata_dir,
            spawn_process,
            spawn_stream,
            kill_process,
            transcode_video,
            cancel_job,
            log_frontend,
            open_logs_folder,
            export_logs,
            download_url,
            media_url,
            list_downloaded_videos,
            finish_close,
            set_video_open,
        ])
        .run(tauri::generate_context!())
        .expect("error");
}