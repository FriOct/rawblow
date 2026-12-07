//! 회전 디스크(HDD, USB 외장 포함) 읽기 직렬화.
//!
//! 디코딩은 CPU 병렬이 이득이지만, HDD에서는 여러 스레드가 서로 다른 파일의 앞부분을 동시에
//! 읽으면 헤드가 파일 사이를 오가며 **오히려 느려진다**. USB 외장 HDD(ARW 70MB × 200장,
//! 콜드 캐시, 썸네일)에서 1스레드 3.3초 vs 2~8스레드 7.3~7.7초로 실측했다.
//! 그래서 회전 디스크 위의 파일은 읽기 구간만 전역 락으로 직렬화하고, 디코딩(CPU)은 락 밖에서
//! 계속 병렬로 돈다. SSD·NVMe·그 밖의 파일시스템은 락을 잡지 않는다.
//!
//! 판정은 Linux에서만 한다(`/sys/dev/block/<maj:min>/queue/rotational`). 다른 OS는 항상 병렬.
//! env `RB_IO_GATE`: `0` 끔, `1` 모든 파일에 강제(실험용).

use std::path::Path;
use std::sync::{Mutex, MutexGuard};

static GATE: Mutex<()> = Mutex::new(());

/// 회전 디스크 파일이면 읽기 락을 돌려준다. 호출자는 읽는 동안 가드를 들고 있으면 된다.
pub fn acquire(path: &Path) -> Option<MutexGuard<'static, ()>> {
    if !serialize(path) {
        return None;
    }
    // 읽기 도중 패닉(손상 파일)으로 오염돼도 락 자체는 쓸 수 있다.
    Some(GATE.lock().unwrap_or_else(|e| e.into_inner()))
}

fn mode() -> Option<bool> {
    static M: std::sync::OnceLock<Option<bool>> = std::sync::OnceLock::new();
    *M.get_or_init(|| match std::env::var("RB_IO_GATE").ok().as_deref() {
        Some("0") => Some(false),
        Some("1") => Some(true),
        _ => None,
    })
}

#[cfg(target_os = "linux")]
fn serialize(path: &Path) -> bool {
    use std::collections::HashMap;
    use std::os::unix::fs::MetadataExt;
    use std::sync::OnceLock;

    if let Some(forced) = mode() {
        return forced;
    }
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    let dev = meta.dev();
    static CACHE: OnceLock<Mutex<HashMap<u64, bool>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(&v) = cache.lock().unwrap_or_else(|e| e.into_inner()).get(&dev) {
        return v;
    }
    let v = is_rotational(dev);
    cache.lock().unwrap_or_else(|e| e.into_inner()).insert(dev, v);
    v
}

#[cfg(not(target_os = "linux"))]
fn serialize(_path: &Path) -> bool {
    mode().unwrap_or(false)
}

/// st_dev(glibc 인코딩)를 major/minor로 나눈다.
#[cfg(target_os = "linux")]
fn major_minor(dev: u64) -> (u64, u64) {
    let major = ((dev >> 8) & 0xfff) | ((dev >> 32) & !0xfff);
    let minor = (dev & 0xff) | ((dev >> 12) & !0xff);
    (major, minor)
}

/// 블록 장치(파티션이면 상위 디스크)의 `queue/rotational`이 1인가. 블록 장치가 아니면(btrfs 등
/// 익명 dev, 네트워크 FS) 알 수 없으므로 false — 네트워크는 병렬 요청이 지연을 숨겨 주므로 직렬화하지 않는다.
#[cfg(target_os = "linux")]
fn is_rotational(dev: u64) -> bool {
    let (major, minor) = major_minor(dev);
    if major == 0 {
        return false;
    }
    let Ok(dir) = std::fs::canonicalize(format!("/sys/dev/block/{major}:{minor}")) else {
        return false;
    };
    let disk = if dir.join("partition").exists() {
        dir.parent().map(|p| p.to_path_buf()).unwrap_or(dir)
    } else {
        dir
    };
    std::fs::read_to_string(disk.join("queue/rotational"))
        .map(|s| s.trim() == "1")
        .unwrap_or(false)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    /// glibc `makedev`.
    fn makedev(maj: u64, min: u64) -> u64 {
        ((maj & 0xfff) << 8) | ((maj & !0xfff) << 32) | (min & 0xff) | ((min & !0xff) << 12)
    }

    #[test]
    fn major_minor_roundtrips_glibc_dev() {
        for (maj, min) in [(8, 17), (259, 3), (8, 300), (4095, 1_000_000)] {
            assert_eq!(major_minor(makedev(maj, min)), (maj, min));
        }
    }

    #[test]
    fn anonymous_dev_is_not_rotational() {
        assert!(!is_rotational(makedev(0, 42)));
    }
}
