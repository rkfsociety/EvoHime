//! Bounded, one-use memory transport for a separately authorized UI snapshot.
//!
//! No IPC route is registered here. The caller must redeem the durable,
//! signed owner lease before creating a transfer, and recheck the active
//! exact grant/project/navigation in the database on every chunk and consume.
//! A durable operation tombstone must prevent a new transfer on replay or
//! after restart; this RAM-only type deliberately does not mint authorization.

pub(super) const MAX_APPEARANCE_SNAPSHOT_BYTES: usize = 160 * 1024;
const MAX_WINDOW_SNAPSHOT_BYTES: usize = 512 * 1024;
const MAX_WINDOW_WIDTH: u32 = 1280;
const MAX_WINDOW_HEIGHT: u32 = 800;
const MAX_WINDOW_TRANSFER_TTL_MS: i64 = 15_000;
pub(super) const MAX_OWNER_CHUNK_BYTES: usize = 4096;
const MAX_APPEARANCE_WIDTH: u32 = 960;
const MAX_APPEARANCE_HEIGHT: u32 = 720;
const MAX_TRANSFER_TTL_MS: i64 = 5_000;

/// The server-created exact authorization identity; no paths or prompts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SnapshotBinding {
    pub connection_id: String,
    pub grant_revision: u64,
    pub owner_session: String,
    pub operation_id: String,
    pub region: String,
    pub navigation_operation_id: Option<String>,
    pub view_generation: Option<String>,
    pub expires_at_ms: i64,
}

/// Do not derive Debug: image bytes must never appear in diagnostic text.
pub(super) struct SnapshotTransfer {
    binding: SnapshotBinding,
    started_at_ms: i64,
    expected_size: usize,
    expected_digest: String,
    width: u32,
    height: u32,
    next_chunk: usize,
    payload: Vec<u8>,
    terminal: bool,
    completed: bool,
}

/// Owned one-time image bytes. Do not retain, log or persist the result.
pub(super) struct SnapshotImage {
    pub width: u32,
    pub height: u32,
    pub bytes: Vec<u8>,
}

impl SnapshotTransfer {
    pub fn new(
        binding: SnapshotBinding,
        now_ms: i64,
        expected_size: usize,
        expected_digest: &str,
        width: u32,
        height: u32,
    ) -> Result<Self, &'static str> {
        let (max_bytes, max_width, max_height, max_ttl) = match binding.region.as_str() {
            "appearance_theme_cards"
                if binding.navigation_operation_id.is_some()
                    && binding.view_generation.is_some() =>
            {
                (
                    MAX_APPEARANCE_SNAPSHOT_BYTES,
                    MAX_APPEARANCE_WIDTH,
                    MAX_APPEARANCE_HEIGHT,
                    MAX_TRANSFER_TTL_MS,
                )
            }
            "app_window"
                if binding.navigation_operation_id.is_none()
                    && binding.view_generation.is_none() =>
            {
                (
                    MAX_WINDOW_SNAPSHOT_BYTES,
                    MAX_WINDOW_WIDTH,
                    MAX_WINDOW_HEIGHT,
                    MAX_WINDOW_TRANSFER_TTL_MS,
                )
            }
            _ => return Err("snapshot_transfer_bounds"),
        };
        if binding.expires_at_ms <= now_ms
            || binding.expires_at_ms > now_ms.saturating_add(max_ttl)
            || !(57..=max_bytes).contains(&expected_size)
            || expected_digest.len() != 64
            || !expected_digest
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            || !(1..=max_width).contains(&width)
            || !(1..=max_height).contains(&height)
        {
            return Err("snapshot_transfer_bounds");
        }
        Ok(Self {
            binding,
            started_at_ms: now_ms,
            expected_size,
            expected_digest: expected_digest.to_owned(),
            width,
            height,
            next_chunk: 0,
            payload: Vec::with_capacity(expected_size),
            terminal: false,
            completed: false,
        })
    }

    fn alive(&self, binding: &SnapshotBinding, now_ms: i64, scope_active: bool) -> bool {
        !self.terminal
            && scope_active
            && &self.binding == binding
            && now_ms >= self.started_at_ms
            && now_ms < self.binding.expires_at_ms
    }

    /// Called by the coordinator on revocation, disconnection, expiry or any
    /// ambiguous transport state. No retry/restart from this transfer.
    pub fn invalidate(&mut self) {
        self.payload.fill(0);
        self.payload.clear();
        self.terminal = true;
        self.completed = false;
    }

    /// Exactly ordered bounded binary chunks decoded from a typed owner-only
    /// request (4KiB plus base64/envelope fits the existing 8KiB ingress cap).
    /// Caller must verify owner socket/lease/generation before invoking.
    pub fn append(
        &mut self,
        binding: &SnapshotBinding,
        now_ms: i64,
        scope_active: bool,
        index: usize,
        bytes: &[u8],
        final_chunk: bool,
    ) -> Result<(), &'static str> {
        if !self.alive(binding, now_ms, scope_active)
            || self.completed
            || index != self.next_chunk
            || bytes.is_empty()
            || bytes.len() > MAX_OWNER_CHUNK_BYTES
            || self.payload.len().saturating_add(bytes.len()) > self.expected_size
            || final_chunk != (self.payload.len().saturating_add(bytes.len()) == self.expected_size)
        {
            self.invalidate();
            return Err("snapshot_transfer_rejected");
        }
        self.payload.extend_from_slice(bytes);
        self.next_chunk += 1;
        if final_chunk {
            if crate::sha256_hex(&self.payload) != self.expected_digest
                || !valid_header(&self.payload, self.width, self.height)
            {
                self.invalidate();
                return Err("snapshot_image_invalid");
            }
            self.completed = true;
        }
        Ok(())
    }

    /// One-time transfer only after exact active scope is revalidated and the
    /// durable receipt's consume transition is committed by the caller.
    pub fn consume(
        &mut self,
        binding: &SnapshotBinding,
        now_ms: i64,
        scope_active: bool,
    ) -> Result<SnapshotImage, &'static str> {
        if !self.alive(binding, now_ms, scope_active) || !self.completed {
            self.invalidate();
            return Err("snapshot_unavailable");
        }
        self.terminal = true;
        self.completed = false;
        Ok(SnapshotImage {
            width: self.width,
            height: self.height,
            bytes: std::mem::take(&mut self.payload),
        })
    }
}

impl Drop for SnapshotTransfer {
    fn drop(&mut self) {
        self.invalidate();
    }
}

// Cheap untrusted-byte guard before transit. The receiver separately checks
// PNG chunks/CRC, pixel inflation bounds and strips no metadata: unsupported
// image encodings must fail closed instead of being silently repaired.
fn valid_header(bytes: &[u8], width: u32, height: u32) -> bool {
    bytes.len() >= 57
        && bytes.starts_with(b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR")
        && bytes.get(16..20) == Some(width.to_be_bytes().as_slice())
        && bytes.get(20..24) == Some(height.to_be_bytes().as_slice())
        && bytes.get(24) == Some(&8)
        && matches!(bytes.get(25), Some(2 | 6))
        && bytes.get(26..29) == Some([0u8, 0, 0].as_slice())
        && bytes.ends_with(b"\x00\x00\x00\x00IEND\xaeB\x60\x82")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn binding() -> SnapshotBinding {
        SnapshotBinding {
            connection_id: "c".into(),
            grant_revision: 2,
            owner_session: "owner".into(),
            operation_id: "operation".into(),
            region: "appearance_theme_cards".into(),
            navigation_operation_id: Some("navigation".into()),
            view_generation: Some("generation".into()),
            expires_at_ms: 100,
        }
    }

    #[test]
    fn region_lineage_and_window_bounds_do_not_expand_appearance_limits() {
        let data = fixture();
        let digest = crate::sha256_hex(&data);
        let appearance = binding();
        assert!(SnapshotTransfer::new(
            appearance.clone(),
            1,
            MAX_APPEARANCE_SNAPSHOT_BYTES + 1,
            &digest,
            1,
            1,
        )
        .is_err());
        assert!(SnapshotTransfer::new(appearance, 1, data.len(), &digest, 961, 1).is_err());
        let window = SnapshotBinding {
            region: "app_window".into(),
            navigation_operation_id: None,
            view_generation: None,
            ..binding()
        };
        assert!(SnapshotTransfer::new(
            window.clone(),
            1,
            MAX_APPEARANCE_SNAPSHOT_BYTES + 1,
            &digest,
            1280,
            800,
        )
        .is_ok());
        assert!(SnapshotTransfer::new(window.clone(), 1, data.len(), &digest, 1281, 800).is_err());
        let mixed = SnapshotBinding {
            navigation_operation_id: Some("navigation".into()),
            ..window
        };
        assert!(SnapshotTransfer::new(mixed, 1, data.len(), &digest, 1, 1).is_err());
    }

    fn fixture() -> Vec<u8> {
        // This fixture is a one-pixel PNG framing sample. Full pixel/CRC
        // validation belongs to the receiver; this transport checks length,
        // digest and cheap bounds only.
        let mut bytes = b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR".to_vec();
        bytes.extend_from_slice(&1u32.to_be_bytes());
        bytes.extend_from_slice(&1u32.to_be_bytes());
        bytes.extend_from_slice(&[8, 6, 0, 0, 0]);
        bytes.resize(57, 0);
        bytes.extend_from_slice(b"\x00\x00\x00\x00IEND\xaeB\x60\x82");
        bytes
    }

    #[test]
    fn exact_ordered_transfer_consumes_once() {
        let binding = binding();
        let data = fixture();
        let mut transfer = SnapshotTransfer::new(
            binding.clone(),
            1,
            data.len(),
            &crate::sha256_hex(&data),
            1,
            1,
        )
        .unwrap();
        transfer
            .append(&binding, 2, true, 0, &data[..20], false)
            .unwrap();
        transfer
            .append(&binding, 3, true, 1, &data[20..], true)
            .unwrap();
        let image = transfer
            .consume(&binding, 4, true)
            .unwrap_or_else(|_| panic!("missing image"));
        assert_eq!(image.bytes, data);
        assert!(transfer.consume(&binding, 5, true).is_err());
    }

    #[test]
    fn stale_owner_scope_order_and_digest_discard_bytes() {
        let binding = binding();
        let data = fixture();
        for case in 0..5 {
            let mut other = binding.clone();
            let mut transfer = SnapshotTransfer::new(
                binding.clone(),
                1,
                data.len(),
                &crate::sha256_hex(&data),
                1,
                1,
            )
            .unwrap();
            let mut corrupted = data.clone();
            let (now, active, index) = match case {
                0 => {
                    other.owner_session = "wrong".into();
                    (2, true, 0)
                }
                1 => (100, true, 0),
                2 => (2, false, 0),
                3 => (2, true, 1),
                _ => {
                    corrupted[30] ^= 1;
                    (2, true, 0)
                }
            };
            assert!(transfer
                .append(&other, now, active, index, &corrupted, true)
                .is_err());
            assert!(transfer.consume(&binding, 2, true).is_err());
            assert!(transfer.payload.is_empty());
        }
    }
}
