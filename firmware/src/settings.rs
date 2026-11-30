//! ekv-backed persistent settings.
//!
//! Two categories of persistent state live here:
//!
//! * The **live** settings the user edits from the menus: max current, target
//!   lye, ramp time. Historically these were top-level atomics; they still
//!   are, for source-compat, but they now mirror the active preset.
//!
//! * The **presets**, **stats** and **personality** in `crate::stats` —
//!   loaded on boot, saved on `SAVE_SETTINGS_CHANNEL`.
//!
//! Bounds are enforced on load and on save; anything out of range is
//! silently ignored (falls back to defaults).

use core::sync::atomic::{AtomicU16, Ordering};

use defmt::Debug2Format;
use ekv::{
    Database, config,
    flash::{self, PageID},
};
use embassy_rp::{
    flash::{Blocking, Flash},
    peripherals::FLASH,
};
use embassy_sync::{
    blocking_mutex::raw::{CriticalSectionRawMutex, NoopRawMutex},
    signal::Signal,
};
use embedded_storage::nor_flash::{NorFlash, ReadNorFlash};

use crate::stats::{
    ACTIVE_PRESET, BOOT_COUNT, BUZZER_PROFILE, LEARN_MODE, PRESET_COUNT, PRESETS, SESSION_COUNT,
    TOTAL_LU_DELIVERED_X10, UPTIME_SECONDS,
};

pub static SAVE_SETTINGS_CHANNEL: Signal<CriticalSectionRawMutex, ()> = Signal::new();

/// Reflect the currently-active preset for legacy code paths that read
/// these atomics directly. Kept for source-compat with the run view.
pub static MAX_CURRENT_UA: AtomicU16 = AtomicU16::new(800);
pub static TARGET_LYE_LU: AtomicU16 = AtomicU16::new(50);
pub static RAMP_TIME_MS: AtomicU16 = AtomicU16::new(1000);

/// Absolute minimum on max current, to prevent the run loop from getting
/// stuck at zero-current (never reaches target).
pub const MIN_CURRENT_UA: u16 = 50;
pub const MAX_CURRENT_UA_CAP: u16 = 2300;
pub const MIN_TARGET_LYE_LU: u16 = 1;
pub const MAX_TARGET_LYE_LU: u16 = 80;
pub const MAX_RAMP_TIME_MS: u16 = 5000;

// -----------------------------------------------------------------------
// NOTE: the RP2040 QSPI on the pre-populated board should be verified to be
// 8 MiB. If the board came with a 4 MiB part (GD25Q32) instead, change
// FLASH_SIZE to 4 << 20 and FLASH_START to 3 << 20.
// -----------------------------------------------------------------------
const FLASH_SIZE: usize = 8 * 1024 * 1024;
const FLASH_START: usize = 6144 * 1024;

#[repr(C, align(4))]
struct AlignedBuf<const N: usize>([u8; N]);

struct DbFlash<T: NorFlash + ReadNorFlash> {
    start: usize,
    flash: T,
}

impl<T: NorFlash + ReadNorFlash> flash::Flash for DbFlash<T> {
    type Error = T::Error;

    fn page_count(&self) -> usize {
        config::MAX_PAGE_COUNT
    }

    async fn erase(&mut self, page_id: PageID) -> Result<(), Self::Error> {
        self.flash.erase(
            (self.start + page_id.index() * config::PAGE_SIZE) as u32,
            (self.start + page_id.index() * config::PAGE_SIZE + config::PAGE_SIZE) as u32,
        )
    }

    async fn read(
        &mut self,
        page_id: PageID,
        offset: usize,
        data: &mut [u8],
    ) -> Result<(), Self::Error> {
        let address = self.start + page_id.index() * config::PAGE_SIZE + offset;
        let mut buf = AlignedBuf([0; config::PAGE_SIZE]);
        self.flash.read(address as u32, &mut buf.0[..data.len()])?;
        data.copy_from_slice(&buf.0[..data.len()]);
        Ok(())
    }

    async fn write(
        &mut self,
        page_id: PageID,
        offset: usize,
        data: &[u8],
    ) -> Result<(), Self::Error> {
        let address = self.start + page_id.index() * config::PAGE_SIZE + offset;
        let mut buf = AlignedBuf([0; config::PAGE_SIZE]);
        buf.0[..data.len()].copy_from_slice(data);
        self.flash.write(address as u32, &buf.0[..data.len()])
    }
}

pub struct SettingsStore<'a> {
    db: Database<DbFlash<Flash<'a, FLASH, Blocking, FLASH_SIZE>>, NoopRawMutex>,
}

impl<'a> SettingsStore<'a> {
    pub async fn new(flash: Flash<'a, FLASH, Blocking, FLASH_SIZE>) -> Self {
        let flash: DbFlash<Flash<_, _, FLASH_SIZE>> = DbFlash {
            flash,
            start: FLASH_START,
        };
        let db = Database::<_, NoopRawMutex>::new(flash, ekv::Config::default());

        if db.mount().await.is_err() {
            // Filesystem missing/corrupt — format. Any prior stats are lost;
            // this is intentional: better a fresh store than crashing.
            db.format().await.unwrap();
        }

        // -------- Load legacy live settings (mirror of active preset) --------
        {
            let tx = db.read_transaction().await;
            let mut buf2 = [0u8; 2];
            let mut buf4 = [0u8; 4];
            let mut buf1 = [0u8; 1];

            if tx.read(b"MAX_CURRENT_UA", &mut buf2).await.is_ok() {
                let v = u16::from_le_bytes(buf2);
                if (MIN_CURRENT_UA..=MAX_CURRENT_UA_CAP).contains(&v) {
                    MAX_CURRENT_UA.store(v, Ordering::Relaxed);
                }
            }
            if tx.read(b"TARGET_LYE_LU", &mut buf2).await.is_ok() {
                let v = u16::from_le_bytes(buf2);
                if (MIN_TARGET_LYE_LU..=MAX_TARGET_LYE_LU).contains(&v) {
                    TARGET_LYE_LU.store(v, Ordering::Relaxed);
                }
            }
            if tx.read(b"RAMP_TIME_MS", &mut buf2).await.is_ok() {
                let v = u16::from_le_bytes(buf2);
                if v <= MAX_RAMP_TIME_MS {
                    RAMP_TIME_MS.store(v, Ordering::Relaxed);
                }
            }

            // -------- Persistent stats --------
            if tx.read(b"TOTAL_LU_X10", &mut buf4).await.is_ok() {
                TOTAL_LU_DELIVERED_X10.store(u32::from_le_bytes(buf4), Ordering::Relaxed);
            }
            if tx.read(b"SESS_COUNT", &mut buf4).await.is_ok() {
                SESSION_COUNT.store(u32::from_le_bytes(buf4), Ordering::Relaxed);
            }
            if tx.read(b"UPTIME_S", &mut buf4).await.is_ok() {
                UPTIME_SECONDS.store(u32::from_le_bytes(buf4), Ordering::Relaxed);
            }
            if tx.read(b"BOOT_COUNT", &mut buf4).await.is_ok() {
                BOOT_COUNT.store(u32::from_le_bytes(buf4), Ordering::Relaxed);
            }

            // -------- Personality --------
            if tx.read(b"BUZZER_PROF", &mut buf1).await.is_ok() && buf1[0] <= 2 {
                BUZZER_PROFILE.store(buf1[0], Ordering::Relaxed);
            }
            if tx.read(b"LEARN_MODE", &mut buf1).await.is_ok() {
                LEARN_MODE.store(if buf1[0] != 0 { 1 } else { 0 }, Ordering::Relaxed);
            }
            if tx.read(b"ACTIVE_PRESET", &mut buf1).await.is_ok()
                && (buf1[0] as usize) < PRESET_COUNT
            {
                ACTIVE_PRESET.store(buf1[0], Ordering::Relaxed);
            }

            // -------- Presets --------
            for (i, slot) in PRESETS.iter().enumerate() {
                let key_cur = preset_key(i, b"CUR");
                let key_lye = preset_key(i, b"LYE");
                let key_ramp = preset_key(i, b"RAMP");
                if tx.read(&key_cur, &mut buf4).await.is_ok() {
                    let v = u32::from_le_bytes(buf4);
                    if v >= MIN_CURRENT_UA as u32 && v <= MAX_CURRENT_UA_CAP as u32 {
                        slot.max_current_ua.store(v, Ordering::Relaxed);
                    }
                }
                if tx.read(&key_lye, &mut buf4).await.is_ok() {
                    let v = u32::from_le_bytes(buf4);
                    if v >= MIN_TARGET_LYE_LU as u32 && v <= MAX_TARGET_LYE_LU as u32 {
                        slot.target_lye_lu.store(v, Ordering::Relaxed);
                    }
                }
                if tx.read(&key_ramp, &mut buf4).await.is_ok() {
                    let v = u32::from_le_bytes(buf4);
                    if v <= MAX_RAMP_TIME_MS as u32 {
                        slot.ramp_time_ms.store(v, Ordering::Relaxed);
                    }
                }
            }
        }

        // Bump boot count on cold boot and reflect the active preset into
        // the legacy top-level atomics so old code paths see the right value.
        BOOT_COUNT.fetch_add(1, Ordering::Relaxed);
        reflect_active_preset();

        Self { db }
    }

    /// Serialize everything the user might care about persisting.
    /// Runs whenever `SAVE_SETTINGS_CHANNEL` is signaled.
    pub async fn tick_forever(&self) {
        loop {
            SAVE_SETTINGS_CHANNEL.wait().await;

            let mut tx = self.db.write_transaction().await;

            // Live settings (mirror of active preset)
            if let Err(e) = tx
                .write(
                    b"MAX_CURRENT_UA",
                    &MAX_CURRENT_UA.load(Ordering::Relaxed).to_le_bytes(),
                )
                .await
            {
                defmt::info!("wr MAX_CURRENT: {}", Debug2Format(&e));
            }
            let _ = tx
                .write(
                    b"TARGET_LYE_LU",
                    &TARGET_LYE_LU.load(Ordering::Relaxed).to_le_bytes(),
                )
                .await;
            let _ = tx
                .write(
                    b"RAMP_TIME_MS",
                    &RAMP_TIME_MS.load(Ordering::Relaxed).to_le_bytes(),
                )
                .await;

            // Stats
            let _ = tx
                .write(
                    b"TOTAL_LU_X10",
                    &TOTAL_LU_DELIVERED_X10.load(Ordering::Relaxed).to_le_bytes(),
                )
                .await;
            let _ = tx
                .write(
                    b"SESS_COUNT",
                    &SESSION_COUNT.load(Ordering::Relaxed).to_le_bytes(),
                )
                .await;
            let _ = tx
                .write(
                    b"UPTIME_S",
                    &UPTIME_SECONDS.load(Ordering::Relaxed).to_le_bytes(),
                )
                .await;
            let _ = tx
                .write(
                    b"BOOT_COUNT",
                    &BOOT_COUNT.load(Ordering::Relaxed).to_le_bytes(),
                )
                .await;

            // Personality
            let _ = tx
                .write(b"BUZZER_PROF", &[BUZZER_PROFILE.load(Ordering::Relaxed)])
                .await;
            let _ = tx
                .write(b"LEARN_MODE", &[LEARN_MODE.load(Ordering::Relaxed)])
                .await;
            let _ = tx
                .write(b"ACTIVE_PRESET", &[ACTIVE_PRESET.load(Ordering::Relaxed)])
                .await;

            // Presets
            for (i, slot) in PRESETS.iter().enumerate() {
                let key_cur = preset_key(i, b"CUR");
                let key_lye = preset_key(i, b"LYE");
                let key_ramp = preset_key(i, b"RAMP");
                let _ = tx
                    .write(
                        &key_cur,
                        &slot.max_current_ua.load(Ordering::Relaxed).to_le_bytes(),
                    )
                    .await;
                let _ = tx
                    .write(
                        &key_lye,
                        &slot.target_lye_lu.load(Ordering::Relaxed).to_le_bytes(),
                    )
                    .await;
                let _ = tx
                    .write(
                        &key_ramp,
                        &slot.ramp_time_ms.load(Ordering::Relaxed).to_le_bytes(),
                    )
                    .await;
            }

            let _ = tx.commit().await;
        }
    }
}

/// Build an ekv key "P{idx}{tag}", e.g. "P0CUR".
fn preset_key(idx: usize, tag: &[u8]) -> [u8; 8] {
    let mut key = [0u8; 8];
    key[0] = b'P';
    key[1] = b'0' + (idx as u8);
    let n = tag.len().min(6);
    key[2..2 + n].copy_from_slice(&tag[..n]);
    key
}

/// Mirror the currently-selected preset into the legacy top-level atomics.
/// Call whenever `ACTIVE_PRESET` changes or a preset's fields are edited.
pub fn reflect_active_preset() {
    let (cur, lye, ramp) = crate::stats::active_preset_snapshot();
    MAX_CURRENT_UA.store(cur.min(MAX_CURRENT_UA_CAP as u32) as u16, Ordering::Relaxed);
    TARGET_LYE_LU.store(lye.min(MAX_TARGET_LYE_LU as u32) as u16, Ordering::Relaxed);
    RAMP_TIME_MS.store(ramp.min(MAX_RAMP_TIME_MS as u32) as u16, Ordering::Relaxed);
}
