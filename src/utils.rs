use hex;

use std::time::{SystemTime, UNIX_EPOCH};

/// 获取当前UNIX时间戳（秒）
pub fn now_ts() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// 获取当前UNIX时间戳（毫秒）
pub fn now_ts_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

/// 将字节切片转为16进制字符串
pub fn bytes_to_hex(bytes: &[u8]) -> String {
    hex::encode(bytes)
}

/// 将16进制字符串转回字节
pub fn hex_to_bytes(hexstr: &str) -> crate::error::Result<Vec<u8>> {
    hex::decode(hexstr).map_err(|e| crate::error::YourCoinError::SerializeError(e.to_string()))
}

/// 简单的哈希工具（blake2b，输出32字节）
pub fn blake2b32(input: &[u8]) -> crate::error::Result<[u8; 32]> {
    use blake2::digest::{Update, VariableOutput};
    use blake2::Blake2bVar;
    let mut hasher =
        Blake2bVar::new(32).map_err(|e| crate::error::YourCoinError::Unknown(format!("{e:?}")))?;
    hasher.update(input);
    let mut res = [0u8; 32];
    hasher
        .finalize_variable(&mut res)
        .map_err(|e| crate::error::YourCoinError::Unknown(format!("{e:?}")))?;
    Ok(res)
}

/// 可打印任意序列化对象为JSON
pub fn print_json<T: serde::Serialize>(obj: &T) {
    let s = serde_json::to_string_pretty(obj).unwrap();
    println!("{}", s);
}

/// Spawn a thread and restart it if it panics.
pub fn spawn_thread_with_restart<F>(mut f: F) -> std::thread::JoinHandle<()>
where
    F: FnMut() + Send + 'static,
{
    std::thread::spawn(move || loop {
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(&mut f)).is_ok() {
            break;
        } else {
            log::error!("[recovery] thread panicked, restarting...");
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
    })
}

/// 环境变量读取，带默认值
pub fn getenv(key: &str, default: &str) -> String {
    std::env::var(key).unwrap_or_else(|_| default.to_string())
}



/// Format a number with `,` as the thousands separator.
pub fn thousands_sep(num: i64) -> String {
    let sign = if num < 0 { "-" } else { "" };
    let s = num.abs().to_string();
    let mut result = String::new();
    let mut count = 0;
    for ch in s.chars().rev() {
        if count != 0 && count % 3 == 0 {
            result.push(',');
        }
        result.push(ch);
        count += 1;
    }
    let body: String = result.chars().rev().collect();
    format!("{}{}", sign, body)
}

// ===== 可继续扩展：日志、定长填充、分片、通用宏等 =====

// 宏：debug打印变量名和值
#[macro_export]
macro_rules! dbgval {
    ($e:expr) => {
        println!("[{} = {:?}]", stringify!($e), $e);
    };
}

// 用法：dbgval!(ledger.commitment);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_now_ts() {
        let t = now_ts();
        assert!(t > 0);
    }

    #[test]
    fn test_hex() {
        let bytes = b"abc";
        let hexstr = bytes_to_hex(bytes);
        let bytes2 = hex_to_bytes(&hexstr).unwrap();
        assert_eq!(bytes.to_vec(), bytes2);
    }

    #[test]
    fn test_blake2b32() {
        let hash = blake2b32(b"yourcoin").unwrap();
        assert_eq!(hash.len(), 32);
    }

    #[test]
    fn test_thousands_sep() {
        assert_eq!(thousands_sep(0), "0");
        assert_eq!(thousands_sep(1_234), "1,234");
        assert_eq!(thousands_sep(-1_234), "-1,234");
        assert_eq!(thousands_sep(12_345_678), "12,345,678");
    }
}
