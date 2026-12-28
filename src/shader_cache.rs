use std::{
    collections::HashMap,
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::SystemTime,
};

use skia_safe::{
    Data,
    gpu::ganesh::context_options::{ContextOptions, PersistentCache, PersistentCacheHandle},
};

pub(crate) const SKIA_VERSION: &str = "m158.4";
pub(crate) const MAX_TOTAL_BYTES: u64 = 32 * 1024 * 1024;
pub(crate) const MAX_ENTRY_BYTES: usize = 8 * 1024 * 1024;

const MAGIC: &[u8; 4] = b"NSKS";
const FORMAT_VERSION: u32 = 1;
const HEADER_LEN: usize = 20;
const CRC32_POLY: u32 = 0xedb8_8320;
const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_OFFSET_ALT: u64 = 0x9e37_79b9_7f4a_7c15;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

const CRC_TABLE: [u32; 256] = make_crc_table();

const fn make_crc_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut j = 0;
        while j < 8 {
            if c & 1 != 0 {
                c = CRC32_POLY ^ (c >> 1);
            } else {
                c >>= 1;
            }
            j += 1;
        }
        table[i] = c;
        i += 1;
    }
    table
}

fn crc32_update(mut crc: u32, bytes: &[u8]) -> u32 {
    for &byte in bytes {
        let idx = ((crc ^ u32::from(byte)) & 0xff) as usize;
        crc = CRC_TABLE[idx] ^ (crc >> 8);
    }
    crc
}

fn crc32_pair(key: &[u8], data: &[u8]) -> u32 {
    let crc = crc32_update(0xffff_ffff, key);
    !crc32_update(crc, data)
}

fn fnv1a_64(seed: u64, bytes: impl Iterator<Item = u8>) -> u64 {
    let mut hash = seed;
    for byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    hash
}

fn hash_key(key: &[u8]) -> u128 {
    let lo = fnv1a_64(FNV_OFFSET, key.iter().copied());
    let hi = fnv1a_64(FNV_OFFSET_ALT, key.iter().rev().copied());
    (u128::from(hi) << 64) | u128::from(lo)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CacheNamespace {
    skia_version: &'static str,
    backend: &'static str,
    pointer_bits: usize,
    identity: String,
}

impl CacheNamespace {
    fn new(backend: &'static str, identity: String) -> Self {
        Self { skia_version: SKIA_VERSION, backend, pointer_bits: std::mem::size_of::<usize>() * 8, identity }
    }

    #[cfg(test)]
    pub(crate) fn with_parts(
        skia_version: &'static str,
        backend: &'static str,
        pointer_bits: usize,
        identity: impl Into<String>,
    ) -> Self {
        Self { skia_version, backend, pointer_bits, identity: identity.into() }
    }

    #[cfg(any(target_os = "linux", target_os = "android", windows))]
    pub(crate) fn vulkan(instance: &ash::Instance, physical: ash::vk::PhysicalDevice) -> Self {
        // SAFETY: plain query of a physical device belonging to the live instance.
        let props = unsafe { instance.get_physical_device_properties(physical) };
        let name = props.device_name_as_c_str().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let mut uuid = String::with_capacity(props.pipeline_cache_uuid.len() * 2);
        for byte in props.pipeline_cache_uuid {
            use std::fmt::Write;
            let _ = write!(&mut uuid, "{byte:02x}");
        }
        let identity =
            format!("{:08x}:{:08x}:{:08x}:{uuid}:{name}", props.vendor_id, props.device_id, props.driver_version);
        Self::new("vulkan", identity)
    }

    #[cfg(any(target_os = "macos", target_os = "ios"))]
    pub(crate) fn metal(device: &objc2::runtime::ProtocolObject<dyn objc2_metal::MTLDevice>) -> Self {
        use objc2_metal::MTLDevice;
        let registry_id = device.registryID();
        let name = device.name();
        Self::new("metal", format!("{registry_id:016x}:{name}"))
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn gl(vendor: &str, renderer: &str, version: &str) -> Self {
        Self::new("gl", format!("{vendor}:{renderer}:{version}"))
    }

    fn dir_name(&self) -> String {
        let digest = fnv1a_64(FNV_OFFSET, self.identity.as_bytes().iter().copied());
        format!("{}-{}-p{}-{digest:016x}", self.skia_version, self.backend, self.pointer_bits)
    }
}

fn platform_cache_dir() -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    {
        std::env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| std::env::var_os("HOME").filter(|h| !h.is_empty()).map(|h| PathBuf::from(h).join(".cache")))
            .map(|p| p.join("nsh-skia"))
    }
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        std::env::var_os("HOME")
            .filter(|h| !h.is_empty())
            .map(|h| PathBuf::from(h).join("Library").join("Caches").join("nsh-skia"))
    }
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("LOCALAPPDATA").filter(|p| !p.is_empty()).map(|p| PathBuf::from(p).join("nsh-skia"))
    }
    #[cfg(target_os = "android")]
    {
        android_cache_dir().map(|p| p.join("nsh-skia"))
    }
    #[cfg(not(any(
        target_os = "linux",
        target_os = "macos",
        target_os = "ios",
        target_os = "windows",
        target_os = "android"
    )))]
    {
        None
    }
}

#[cfg(target_os = "android")]
fn android_cache_dir() -> Option<PathBuf> {
    use nsh::jni::objects::{JObject, JString};

    nsh::with_env(|env| {
        // why: with_env fails before NSH has set up JNI, so ndk-context is read only after it did.
        let context = ndk_context::android_context().context();
        // SAFETY: ndk-context holds a global reference to the application context for the life of the process.
        let context = unsafe { JObject::from_raw(context.cast()) };
        let dir = env.call_method(&context, "getCacheDir", "()Ljava/io/File;", &[])?.l()?;
        let path = env.call_method(&dir, "getAbsolutePath", "()Ljava/lang/String;", &[])?.l()?;
        let path = JString::from(path);
        let path = String::from(env.get_string(&path)?);
        Ok(PathBuf::from(path))
    })
    .ok()
}

struct EntryMeta {
    size: u64,
    mtime: SystemTime,
    order: u64,
}

struct Index {
    entries: HashMap<String, EntryMeta>,
    total_bytes: u64,
    next_order: u64,
}

impl Index {
    fn scan(dir: &Path) -> Self {
        let mut entries = HashMap::new();
        let mut total_bytes = 0u64;
        if let Ok(read_dir) = fs::read_dir(dir) {
            for item in read_dir.flatten() {
                let path = item.path();
                if path.extension().and_then(|e| e.to_str()) != Some("bin") {
                    continue;
                }
                let Some(name) = path.file_name().and_then(|n| n.to_str()).map(str::to_owned) else {
                    continue;
                };
                let Ok(meta) = item.metadata() else {
                    continue;
                };
                if !meta.is_file() {
                    continue;
                }
                let size = meta.len();
                let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                entries.insert(name, EntryMeta { size, mtime, order: 0 });
                total_bytes = total_bytes.saturating_add(size);
            }
        }
        Self { entries, total_bytes, next_order: 1 }
    }

    fn record(&mut self, name: String, size: u64, mtime: SystemTime) {
        if let Some(old) = self.entries.remove(&name) {
            self.total_bytes = self.total_bytes.saturating_sub(old.size);
        }
        let order = self.next_order;
        self.next_order = self.next_order.saturating_add(1);
        self.entries.insert(name, EntryMeta { size, mtime, order });
        self.total_bytes = self.total_bytes.saturating_add(size);
    }

    fn remove(&mut self, name: &str) {
        if let Some(old) = self.entries.remove(name) {
            self.total_bytes = self.total_bytes.saturating_sub(old.size);
        }
    }

    fn evict_over_limit(&mut self, dir: &Path, max_total_bytes: u64) {
        if self.total_bytes <= max_total_bytes {
            return;
        }
        let mut victims: Vec<(SystemTime, u64, String, u64)> =
            self.entries.iter().map(|(name, meta)| (meta.mtime, meta.order, name.clone(), meta.size)).collect();
        victims.sort();
        for (_, _, name, size) in victims {
            if self.total_bytes <= max_total_bytes {
                break;
            }
            let _ = fs::remove_file(dir.join(&name));
            self.entries.remove(&name);
            self.total_bytes = self.total_bytes.saturating_sub(size);
        }
    }
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Stats {
    pub(crate) loads: u64,
    pub(crate) hits: u64,
    pub(crate) stores: u64,
}

enum DecodeError {
    Corrupt,
    KeyMismatch,
}

fn encode_entry(key: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    let key_len = u32::try_from(key.len()).ok()?;
    let data_len = u32::try_from(data.len()).ok()?;
    let total_len = HEADER_LEN.checked_add(key.len())?.checked_add(data.len())?;
    let crc = crc32_pair(key, data);
    let mut buf = Vec::with_capacity(total_len);
    buf.extend_from_slice(MAGIC);
    buf.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
    buf.extend_from_slice(&key_len.to_le_bytes());
    buf.extend_from_slice(&data_len.to_le_bytes());
    buf.extend_from_slice(&crc.to_le_bytes());
    buf.extend_from_slice(key);
    buf.extend_from_slice(data);
    Some(buf)
}

fn decode_entry<'a>(bytes: &'a [u8], expected_key: &[u8]) -> Result<&'a [u8], DecodeError> {
    if bytes.len() < HEADER_LEN {
        return Err(DecodeError::Corrupt);
    }
    if &bytes[0..4] != MAGIC {
        return Err(DecodeError::Corrupt);
    }
    let version = u32::from_le_bytes(bytes[4..8].try_into().map_err(|_| DecodeError::Corrupt)?);
    if version != FORMAT_VERSION {
        return Err(DecodeError::Corrupt);
    }
    let key_len = u32::from_le_bytes(bytes[8..12].try_into().map_err(|_| DecodeError::Corrupt)?) as usize;
    let data_len = u32::from_le_bytes(bytes[12..16].try_into().map_err(|_| DecodeError::Corrupt)?) as usize;
    let expected_crc = u32::from_le_bytes(bytes[16..20].try_into().map_err(|_| DecodeError::Corrupt)?);
    let expected_total =
        HEADER_LEN.checked_add(key_len).and_then(|n| n.checked_add(data_len)).ok_or(DecodeError::Corrupt)?;
    if bytes.len() != expected_total {
        return Err(DecodeError::Corrupt);
    }
    let key_end = HEADER_LEN + key_len;
    let stored_key = &bytes[HEADER_LEN..key_end];
    let stored_data = &bytes[key_end..];
    if crc32_pair(stored_key, stored_data) != expected_crc {
        return Err(DecodeError::Corrupt);
    }
    if stored_key != expected_key {
        return Err(DecodeError::KeyMismatch);
    }
    Ok(stored_data)
}

pub(crate) struct DiskShaderCache {
    dir: PathBuf,
    max_total_bytes: u64,
    max_entry_bytes: usize,
    index: Mutex<Index>,
    seq: AtomicU64,
    loads: AtomicU64,
    hits: AtomicU64,
    stores: AtomicU64,
}

impl DiskShaderCache {
    pub(crate) fn open(base_dir: &Path, namespace: &CacheNamespace) -> Option<Arc<Self>> {
        Self::with_limits(base_dir, namespace, MAX_TOTAL_BYTES, MAX_ENTRY_BYTES)
    }

    pub(crate) fn with_limits(
        base_dir: &Path,
        namespace: &CacheNamespace,
        max_total_bytes: u64,
        max_entry_bytes: usize,
    ) -> Option<Arc<Self>> {
        let dir = base_dir.join(namespace.dir_name());
        fs::create_dir_all(&dir).ok()?;
        let index = Index::scan(&dir);
        Some(Arc::new(Self {
            dir,
            max_total_bytes,
            max_entry_bytes,
            index: Mutex::new(index),
            seq: AtomicU64::new(0),
            loads: AtomicU64::new(0),
            hits: AtomicU64::new(0),
            stores: AtomicU64::new(0),
        }))
    }

    pub(crate) fn load(&self, key: &Data) -> Option<Data> {
        self.loads.fetch_add(1, Ordering::Relaxed);
        let key_bytes = key.as_bytes();
        let hash = hash_key(key_bytes);
        let name = format!("{hash:032x}.bin");
        let path = self.dir.join(&name);
        let mut index = self.index.lock().unwrap_or_else(|e| e.into_inner());
        let bytes = fs::read(&path).ok()?;
        match decode_entry(&bytes, key_bytes) {
            Ok(data) => {
                self.hits.fetch_add(1, Ordering::Relaxed);
                Some(Data::new_copy(data))
            }
            Err(DecodeError::Corrupt) => {
                let _ = fs::remove_file(&path);
                index.remove(&name);
                None
            }
            Err(DecodeError::KeyMismatch) => None,
        }
    }

    pub(crate) fn store(&self, key: &Data, data: &Data, _description: &str) {
        let key_bytes = key.as_bytes();
        let data_bytes = data.as_bytes();
        if data_bytes.len() > self.max_entry_bytes {
            return;
        }
        let Some(encoded) = encode_entry(key_bytes, data_bytes) else {
            return;
        };
        let encoded_len = encoded.len() as u64;
        if encoded_len > self.max_total_bytes {
            return;
        }
        let hash = hash_key(key_bytes);
        let name = format!("{hash:032x}.bin");
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        let tmp_path = self.dir.join(format!("{hash:032x}.{}.{seq}.tmp", std::process::id()));
        let final_path = self.dir.join(&name);

        let mut index = self.index.lock().unwrap_or_else(|e| e.into_inner());
        if fs::create_dir_all(&self.dir).is_err() {
            return;
        }
        let written = (|| -> std::io::Result<()> {
            let mut file = File::create(&tmp_path)?;
            file.write_all(&encoded)?;
            file.flush()?;
            drop(file);
            fs::rename(&tmp_path, &final_path)?;
            Ok(())
        })();
        if written.is_err() {
            let _ = fs::remove_file(&tmp_path);
            return;
        }
        let mtime = fs::metadata(&final_path).and_then(|m| m.modified()).unwrap_or_else(|_| SystemTime::now());
        index.record(name, encoded_len, mtime);
        index.evict_over_limit(&self.dir, self.max_total_bytes);
        self.stores.fetch_add(1, Ordering::Relaxed);
    }

    #[cfg(test)]
    pub(crate) fn stats(&self) -> Stats {
        Stats {
            loads: self.loads.load(Ordering::Relaxed),
            hits: self.hits.load(Ordering::Relaxed),
            stores: self.stores.load(Ordering::Relaxed),
        }
    }
}

struct SharedDiskCache(Arc<DiskShaderCache>);

impl PersistentCache for SharedDiskCache {
    fn load(&self, key: &Data) -> Option<Data> {
        DiskShaderCache::load(&self.0, key)
    }

    fn store(&self, key: &Data, data: &Data, description: &str) {
        DiskShaderCache::store(&self.0, key, data, description);
    }
}

pub(crate) fn attach(options: &mut ContextOptions, namespace: &CacheNamespace) -> Option<PersistentCacheHandle> {
    let base_dir = platform_cache_dir()?;
    let cache = DiskShaderCache::open(&base_dir, namespace)?;
    let handle = PersistentCacheHandle::new(SharedDiskCache(cache));
    options.set_persistent_cache(Some(&handle));
    Some(handle)
}

#[cfg(any(target_os = "linux", all(test, any(target_os = "android", windows))))]
pub(crate) fn flush_vk_pipeline_cache(context: &mut skia_safe::gpu::DirectContext) {
    if context.has_new_vk_pipeline_cache_data() {
        context.store_vk_pipeline_cache_data_with_max_size(MAX_ENTRY_BYTES);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let n = COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("nsh-skia-shader-cache-{label}-{}-{n}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    #[cfg(not(target_os = "android"))]
    #[test]
    fn every_platform_names_a_cache_directory_of_its_own() {
        let dir = platform_cache_dir().expect("a cache directory");
        assert!(dir.is_absolute() && dir.ends_with("nsh-skia"), "{}", dir.display());
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn bin_files(dir: &Path) -> Vec<PathBuf> {
        fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("bin"))
            .collect()
    }

    #[test]
    fn round_trip_persists_entry_across_reopen() {
        let temp = TempDir::new("round-trip");
        let ns = CacheNamespace::with_parts(SKIA_VERSION, "vulkan", 64, "vendor:device:driver");
        let cache = DiskShaderCache::with_limits(&temp.0, &ns, MAX_TOTAL_BYTES, MAX_ENTRY_BYTES).unwrap();
        let key = Data::new_copy(b"shader-key");
        let value = Data::new_copy(b"compiled-binary-payload");
        cache.store(&key, &value, "test");
        assert_eq!(cache.stats(), Stats { loads: 0, hits: 0, stores: 1 });
        drop(cache);

        let reopened = DiskShaderCache::with_limits(&temp.0, &ns, MAX_TOTAL_BYTES, MAX_ENTRY_BYTES).unwrap();
        let loaded = reopened.load(&key).expect("persisted entry");
        assert_eq!(loaded.as_bytes(), value.as_bytes());
        assert_eq!(reopened.stats(), Stats { loads: 1, hits: 1, stores: 0 });
    }

    #[test]
    fn atomic_write_leaves_no_tmp_files() {
        let temp = TempDir::new("atomic");
        let ns = CacheNamespace::with_parts(SKIA_VERSION, "metal", 64, "0001:apple");
        let cache = DiskShaderCache::with_limits(&temp.0, &ns, MAX_TOTAL_BYTES, MAX_ENTRY_BYTES).unwrap();
        for i in 0..5u8 {
            cache.store(&Data::new_copy(&[i]), &Data::new_copy(&[i; 32]), "entry");
        }
        let entries: Vec<PathBuf> = fs::read_dir(&cache.dir).unwrap().flatten().map(|e| e.path()).collect();
        assert_eq!(entries.len(), 5);
        assert!(entries.iter().all(|p| p.extension().and_then(|e| e.to_str()) == Some("bin")));
        assert!(entries.iter().all(|p| p.extension().and_then(|e| e.to_str()) != Some("tmp")));
    }

    #[test]
    fn corrupt_truncated_and_wrong_crc_entries_are_deleted_on_load() {
        let temp = TempDir::new("corrupt");
        let ns = CacheNamespace::with_parts(SKIA_VERSION, "gl", 64, "vendor:renderer:version");
        let cache = DiskShaderCache::with_limits(&temp.0, &ns, MAX_TOTAL_BYTES, MAX_ENTRY_BYTES).unwrap();
        let key = Data::new_copy(b"corrupt-key");
        let value = Data::new_copy(b"corrupt-value");
        let path = cache.dir.join(format!("{:032x}.bin", hash_key(key.as_bytes())));

        let cases: &[fn(&mut Vec<u8>)] = &[
            |buf| buf.truncate(HEADER_LEN - 1),
            |buf| buf[0] ^= 0xff,
            |buf| buf[4] = 99,
            |buf| {
                let new_len = buf.len() - 1;
                buf.truncate(new_len);
            },
            |buf| {
                let last = buf.len() - 1;
                buf[last] ^= 0x01;
            },
        ];

        for corrupt in cases {
            cache.store(&key, &value, "test");
            let mut raw = fs::read(&path).unwrap();
            corrupt(&mut raw);
            fs::write(&path, raw).unwrap();
            assert!(cache.load(&key).is_none());
            assert!(!path.exists());
        }
    }

    #[test]
    fn namespace_mismatch_misses() {
        let temp = TempDir::new("namespace");
        let key = Data::new_copy(b"shared-key");
        let value = Data::new_copy(b"shared-val");
        let base = CacheNamespace::with_parts(SKIA_VERSION, "vulkan", 64, "dev-a");
        let c1 = DiskShaderCache::with_limits(&temp.0, &base, MAX_TOTAL_BYTES, MAX_ENTRY_BYTES).unwrap();
        c1.store(&key, &value, "base");

        let others = [
            CacheNamespace::with_parts("m999.0", "vulkan", 64, "dev-a"),
            CacheNamespace::with_parts(SKIA_VERSION, "metal", 64, "dev-a"),
            CacheNamespace::with_parts(SKIA_VERSION, "vulkan", 32, "dev-a"),
            CacheNamespace::with_parts(SKIA_VERSION, "vulkan", 64, "dev-b"),
        ];
        for other in others {
            let c2 = DiskShaderCache::with_limits(&temp.0, &other, MAX_TOTAL_BYTES, MAX_ENTRY_BYTES).unwrap();
            assert!(c2.load(&key).is_none());
        }
    }

    #[test]
    fn size_cap_evicts_oldest_entries() {
        let temp = TempDir::new("evict");
        let ns = CacheNamespace::with_parts(SKIA_VERSION, "vulkan", 64, "evict");
        let entry_size = (HEADER_LEN + 1 + 16) as u64;
        let cache = DiskShaderCache::with_limits(&temp.0, &ns, entry_size * 2, MAX_ENTRY_BYTES).unwrap();
        for i in 0..4u8 {
            cache.store(&Data::new_copy(&[i]), &Data::new_copy(&[i; 16]), "evict");
        }
        assert_eq!(bin_files(&cache.dir).len(), 2);
        assert!(cache.load(&Data::new_copy(&[0])).is_none());
        assert!(cache.load(&Data::new_copy(&[1])).is_none());
        assert!(cache.load(&Data::new_copy(&[2])).is_some());
        assert!(cache.load(&Data::new_copy(&[3])).is_some());
    }

    #[test]
    fn entry_exceeding_max_size_is_skipped() {
        let temp = TempDir::new("max-entry");
        let ns = CacheNamespace::with_parts(SKIA_VERSION, "metal", 64, "max-entry");
        let cache = DiskShaderCache::with_limits(&temp.0, &ns, MAX_TOTAL_BYTES, 8).unwrap();
        let key = Data::new_copy(b"big");
        cache.store(&key, &Data::new_copy(&[7u8; 9]), "too-big");
        assert!(cache.load(&key).is_none());
        assert_eq!(cache.stats().stores, 0);
        assert!(bin_files(&cache.dir).is_empty());
    }

    #[cfg(any(target_os = "macos", target_os = "ios"))]
    struct TestGpu {
        context: skia_safe::gpu::DirectContext,
        namespace: CacheNamespace,
        _queue: objc2::rc::Retained<objc2::runtime::ProtocolObject<dyn objc2_metal::MTLCommandQueue>>,
    }

    #[cfg(any(target_os = "macos", target_os = "ios"))]
    fn make_test_gpu(options: &ContextOptions) -> Option<TestGpu> {
        use objc2_metal::{MTLCreateSystemDefaultDevice, MTLDevice};
        use skia_safe::gpu::{direct_contexts, mtl};

        let device = MTLCreateSystemDefaultDevice()?;
        let queue = device.newCommandQueue()?;
        let namespace = CacheNamespace::metal(&device);
        // SAFETY: device and queue are live Metal objects retained by Skia.
        let backend = unsafe {
            mtl::BackendContext::new(
                std::ptr::from_ref(&*device) as mtl::Handle,
                std::ptr::from_ref(&*queue) as mtl::Handle,
            )
        };
        let context = direct_contexts::make_metal(&backend, Some(options))?;
        Some(TestGpu { context, namespace, _queue: queue })
    }

    #[cfg(any(target_os = "linux", target_os = "android", windows))]
    struct TestGpu {
        context: skia_safe::gpu::DirectContext,
        namespace: CacheNamespace,
        _vk: crate::vulkan::Vk,
    }

    #[cfg(any(target_os = "linux", target_os = "android", windows))]
    fn make_test_gpu(options: &ContextOptions) -> Option<TestGpu> {
        use ash::vk::{self, Handle};
        use skia_safe::gpu::{direct_contexts, vk as sk};

        let vk = crate::vulkan::Vk::new(&[], &[])?;
        let namespace = CacheNamespace::vulkan(&vk.instance, vk.physical);
        let context = {
            let get_proc = |of: sk::GetProcOf| -> sk::GetProcResult {
                // SAFETY: Skia queries entry points on the live instance and device below.
                let found = unsafe {
                    match of {
                        sk::GetProcOf::Instance(instance, name) => {
                            (vk.entry.static_fn().get_instance_proc_addr)(vk::Instance::from_raw(instance as u64), name)
                        }
                        sk::GetProcOf::Device(device, name) => {
                            (vk.instance.fp_v1_0().get_device_proc_addr)(vk::Device::from_raw(device as u64), name)
                        }
                    }
                };
                found.map_or(std::ptr::null(), |f| f as sk::GetProcResult)
            };
            let backend = sk::BackendContext::new_builder(
                vk.instance.handle().as_raw() as _,
                vk.physical.as_raw() as _,
                vk.device.handle().as_raw() as _,
                (vk.queue.as_raw() as _, vk.family as usize),
                &get_proc,
                Some(sk::Version::new(1, 1, 0)),
            );
            // SAFETY: vk is dropped after context in TestGpu field order.
            let backend = unsafe { backend.build() };
            direct_contexts::make_vulkan(&backend, Some(options))?
        };
        Some(TestGpu { context, namespace, _vk: vk })
    }

    fn draw_shaded_scene(context: &mut skia_safe::gpu::DirectContext) {
        use skia_safe::{Color4f, ColorType, ImageInfo, Paint, Rect, TileMode, gpu, gradient, image_filters};

        let info = ImageInfo::new_n32_premul((64, 64), None).with_color_type(ColorType::RGBA8888);
        let mut surface = gpu::surfaces::render_target(
            context,
            gpu::Budgeted::Yes,
            &info,
            None,
            gpu::SurfaceOrigin::TopLeft,
            None,
            false,
            None,
        )
        .expect("offscreen surface");
        let colors = [Color4f::new(1.0, 0.2, 0.1, 1.0), Color4f::new(0.1, 0.4, 1.0, 1.0)];
        let grad_colors = gradient::Colors::new(&colors, None, TileMode::Clamp, None);
        let grad = gradient::Gradient::new(grad_colors, gradient::Interpolation::default());
        let shader = gradient::shaders::linear_gradient(((0.0, 0.0), (64.0, 64.0)), &grad, None).expect("gradient");
        let mut paint = Paint::default();
        paint.set_anti_alias(true);
        paint.set_shader(shader);
        paint.set_image_filter(image_filters::blur((3.0, 3.0), TileMode::Decal, None, None));
        let canvas = surface.canvas();
        canvas.clear(Color4f::new(0.0, 0.0, 0.0, 0.0));
        canvas.draw_round_rect(Rect::from_xywh(8.0, 8.0, 48.0, 48.0), 8.0, 8.0, &paint);
        context.flush_submit_and_sync_cpu().expect("flush");
        #[cfg(any(target_os = "linux", target_os = "android", windows))]
        flush_vk_pipeline_cache(context);
    }

    #[test]
    fn ganesh_persistent_cache_hits_on_second_context() {
        let Some(probe) = make_test_gpu(&ContextOptions::default()) else {
            crate::no_gpu("no Ganesh GPU backend available");
            return;
        };
        let namespace = probe.namespace.clone();
        drop(probe);

        let temp = TempDir::new("ganesh-hit");
        let cache = DiskShaderCache::with_limits(&temp.0, &namespace, MAX_TOTAL_BYTES, MAX_ENTRY_BYTES).unwrap();

        let handle1 = PersistentCacheHandle::new(SharedDiskCache(Arc::clone(&cache)));
        let mut options1 = ContextOptions::default();
        options1.set_persistent_cache(Some(&handle1));
        let mut gpu1 = make_test_gpu(&options1).expect("first context");
        draw_shaded_scene(&mut gpu1.context);
        drop(gpu1);
        drop(handle1);
        let after_first = cache.stats();
        assert!(after_first.stores > 0, "expected stores > 0 after first context, got {after_first:?}");

        let handle2 = PersistentCacheHandle::new(SharedDiskCache(Arc::clone(&cache)));
        let mut options2 = ContextOptions::default();
        options2.set_persistent_cache(Some(&handle2));
        let mut gpu2 = make_test_gpu(&options2).expect("second context");
        draw_shaded_scene(&mut gpu2.context);
        drop(gpu2);
        drop(handle2);
        let after_second = cache.stats();
        assert!(after_second.loads > after_first.loads, "expected loads to increase, got {after_second:?}");
        assert!(after_second.hits > 0, "expected cache hit on second context, got {after_second:?}");
    }

    #[test]
    fn panicking_persistent_cache_does_not_abort() {
        struct PanickingCache;

        impl PersistentCache for PanickingCache {
            fn load(&self, _key: &Data) -> Option<Data> {
                panic!("load boom");
            }

            fn store(&self, _key: &Data, _data: &Data, _description: &str) {
                panic!("store boom");
            }
        }

        impl Drop for PanickingCache {
            fn drop(&mut self) {
                panic!("drop boom");
            }
        }

        let handle = PersistentCacheHandle::new(PanickingCache);
        let mut options = ContextOptions::default();
        options.set_persistent_cache(Some(&handle));
        if let Some(mut gpu) = make_test_gpu(&options) {
            draw_shaded_scene(&mut gpu.context);
            drop(gpu);
        }
        drop(handle);
    }
}
