//! HDD 처리량 벤치: 폴더의 사진을 N개 스레드로 썸네일(320)·프리뷰(1600) 디코딩하고 벽시계 시간을 잰다.
//! 사용: hdd_bench <folder> <threads> [thumb|preview|exif] [count]
//!   exif: 폴더 열 때 촬영시각 정렬이 하는 일(전 파일 read_exif)을 잰다.
//! 콜드 캐시 측정은 실행 전에 `python3 -c 'os.posix_fadvise(fd,0,0,DONTNEED)'`로 페이지 캐시를 비운다.

use rawblow_core::decode::{self, decode_file, DecodeOptions};
use rawblow_core::model::is_supported;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let dir = &a[1];
    let threads: usize = a[2].parse().unwrap();
    let mode = a.get(3).map(|s| s.as_str()).unwrap_or("thumb");
    let edge: u32 = if mode == "preview" { 1600 } else { 320 };
    let count: usize = a.get(4).and_then(|s| s.parse().ok()).unwrap_or(usize::MAX);
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_file() && is_supported(p))
        .collect();
    files.sort();
    files.truncate(count);
    let next = AtomicUsize::new(0);
    let bytes = AtomicUsize::new(0);
    let errs = AtomicUsize::new(0);
    let t = Instant::now();
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                if i >= files.len() {
                    break;
                }
                let _ = decode::take_bytes_read();
                if mode == "exif" {
                    if rawblow_core::meta::read_exif(&files[i]).is_none() {
                        errs.fetch_add(1, Ordering::Relaxed);
                    }
                    continue;
                }
                match decode_file(&files[i], DecodeOptions { full_raw: false, max_edge: Some(edge) }) {
                    Ok(_) => {}
                    Err(_) => {
                        errs.fetch_add(1, Ordering::Relaxed);
                    }
                }
                bytes.fetch_add(decode::take_bytes_read() as usize, Ordering::Relaxed);
            });
        }
    });
    let w = t.elapsed().as_secs_f64();
    println!(
        "{} files, {} threads, edge {}: {:.2}s  {:.1} files/s  read {:.0}MB  errs {}",
        files.len(), threads, edge, w, files.len() as f64 / w, bytes.load(Ordering::Relaxed) as f64 / 1e6, errs.load(Ordering::Relaxed)
    );
}
