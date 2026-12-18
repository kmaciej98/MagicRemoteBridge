// SPDX-License-Identifier: Apache-2.0

//! The large cursor of this program, and the neutral pointer speed. The way back is in [`crate::user_task`].

use windows::Win32::{
    Foundation::POINT,
    Graphics::Gdi::{GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST},
    UI::WindowsAndMessaging::{
        CopyIcon, CreateIconFromResourceEx, DestroyIcon, GetCursorPos, SetSystemCursor,
        SystemParametersInfoW, HCURSOR, HICON, LR_DEFAULTCOLOR, OCR_APPSTARTING, OCR_CROSS,
        OCR_HAND, OCR_HELP, OCR_IBEAM, OCR_NO, OCR_NORMAL, OCR_SIZEALL, OCR_SIZENESW, OCR_SIZENS,
        OCR_SIZENWSE, OCR_SIZEWE, OCR_UP, OCR_WAIT, SPI_SETMOUSE, SPI_SETMOUSESPEED,
        SYSTEM_CURSOR_ID, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    },
};

use crate::{error::Context, Error, Result};

/// The same artwork in several sizes, made from `pointer.svg`.
const POINTER: &[u8] = include_bytes!("../../../../app/icons/pointer.cur");

/// Everything a program usually shows. Programs with cursors of their own keep them.
const REPLACED: [SYSTEM_CURSOR_ID; 14] = [
    OCR_NORMAL,
    OCR_IBEAM,
    OCR_HAND,
    OCR_WAIT,
    OCR_APPSTARTING,
    OCR_CROSS,
    OCR_UP,
    OCR_SIZENWSE,
    OCR_SIZENESW,
    OCR_SIZEWE,
    OCR_SIZENS,
    OCR_SIZEALL,
    OCR_NO,
    OCR_HELP,
];

/// "Change it now, but do not write it into the settings of the user."
const ONLY_NOW: SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS = SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0);

/// Replaces the cursors of Windows in this session until they are loaded again. `size` is
/// [`crate::config::Config::pointer_size`].
pub fn show(size: u8) -> Result<()> {
    let cursor = Cursor::load(wanted_size(size))?;
    for id in REPLACED {
        // SAFETY: The cursor is valid. SetSystemCursor takes over what it gets, so it gets a copy.
        let copy = unsafe { CopyIcon(cursor.0) }.context("copying the cursor")?;
        // SAFETY: The copy is valid and not used afterwards.
        unsafe { SetSystemCursor(HCURSOR(copy.0), id) }.context("replacing a cursor")?;
    }
    Ok(())
}

/// One pixel for one step and no acceleration, until it is set again.
pub fn set_neutral_speed() -> Result<()> {
    set_speed(10, [0, 0, 0])
}

/// `acceleration` are the two thresholds and whether it is on, as in the registry.
pub fn set_speed(speed: u32, mut acceleration: [i32; 3]) -> Result<()> {
    // SAFETY: This action takes the speed itself in place of a pointer.
    unsafe {
        SystemParametersInfoW(
            SPI_SETMOUSESPEED,
            0,
            Some(speed as usize as *mut _),
            ONLY_NOW,
        )
    }
    .context("setting the pointer speed")?;
    // SAFETY: This action takes a pointer to three integers.
    unsafe {
        SystemParametersInfoW(
            SPI_SETMOUSE,
            0,
            Some(acceleration.as_mut_ptr().cast()),
            ONLY_NOW,
        )
    }
    .context("setting the pointer acceleration")
}

struct Cursor(HICON);

impl Cursor {
    fn load(size: u32) -> Result<Self> {
        let image = best_image(POINTER, size)
            .ok_or_else(|| Error::Other("the cursor is damaged".into()))?;
        let size = size as i32;
        // SAFETY: The image is complete. 0x00030000 is the only version of the format there is.
        unsafe { CreateIconFromResourceEx(&image, false, 0x0003_0000, size, size, LR_DEFAULTCOLOR) }
            .map(Self)
            .context("creating the cursor")
    }
}

impl Drop for Cursor {
    fn drop(&mut self) {
        // SAFETY: We created it and only copies of it are in use.
        let _ = unsafe { DestroyIcon(self.0) };
    }
}

/// Finds the smallest image that is at least as large as wanted, otherwise the largest. Returns it the way Windows wants it:
/// like in a resource, where the hot spot comes first.
fn best_image(file: &[u8], size: u32) -> Option<Vec<u8>> {
    let u16_at = |at: usize| Some(u16::from_le_bytes(*file.get(at..)?.first_chunk()?));
    let u32_at = |at: usize| Some(u32::from_le_bytes(*file.get(at..)?.first_chunk()?) as usize);
    let count = usize::from(u16_at(4)?);
    // Zero stands for 256.
    let width = |entry: usize| {
        file.get(entry)
            .map(|&w| if w == 0 { 256 } else { u32::from(w) })
    };
    let entries = || (0..count).map(|i| 6 + i * 16);
    let large_enough = entries()
        .filter(|&e| width(e) >= Some(size))
        .min_by_key(|&e| width(e));
    let entry = large_enough.or_else(|| entries().max_by_key(|&e| width(e)))?;
    let (length, offset) = (u32_at(entry + 8)?, u32_at(entry + 12)?);
    let hot_spot = file.get(entry + 4..entry + 8)?;
    let image = file.get(offset..offset.checked_add(length)?)?;
    Some([hot_spot, image].concat())
}

/// For the screen the pointer is on, in pixels. Always the size of one of the images, which is sharper than one that Windows
/// makes smaller or larger. `size` is [`crate::config::Config::pointer_size`].
pub fn wanted_size(size: u8) -> u32 {
    closest_image(POINTER, size_for(screen_height(), size)).unwrap_or(64)
}

/// At 100 %: 64 pixels on a Full HD screen, 128 on a 4K one, where they look the same for somebody on the sofa.
fn size_for(screen_height: u32, percent: u8) -> u32 {
    screen_height * 64 * u32::from(percent) / (1080 * 100)
}

/// The width of the image that comes closest to `size`, the larger one if two are equally close.
fn closest_image(file: &[u8], size: u32) -> Option<u32> {
    let count = usize::from(u16::from_le_bytes(*file.get(4..)?.first_chunk()?));
    let widths = (0..count).filter_map(|i| {
        file.get(6 + i * 16)
            .map(|&w| if w == 0 { 256 } else { u32::from(w) })
    });
    widths.min_by_key(|&w| (w.abs_diff(size), std::cmp::Reverse(w)))
}

/// The height of the screen with the cursor, in real pixels.
fn screen_height() -> u32 {
    let mut position = POINT::default();
    // SAFETY: The pointer is for the result. If it fails the main screen is used.
    let _ = unsafe { GetCursorPos(&mut position) };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: Returns a valid handle for every position, and the structure has its size set.
    let known = unsafe {
        GetMonitorInfoW(
            MonitorFromPoint(position, MONITOR_DEFAULTTONEAREST),
            &mut info,
        )
    };
    if known.as_bool() {
        (info.rcMonitor.bottom - info.rcMonitor.top).unsigned_abs()
    } else {
        1080
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(
            [720, 1080, 1440, 2160].map(|h| size_for(h, 100)),
            [42, 64, 85, 128]
        );
        assert_eq!(size_for(2160, 75), 96);
        let closest = |size| closest_image(POINTER, size).unwrap();
        assert_eq!(
            [0, 30, 40, 48, 50, 72, 80, 100, 1000].map(closest),
            [32, 32, 48, 48, 48, 64, 96, 96, 256]
        );
        // The new default on the usual screens, and the smallest and largest setting.
        assert_eq!([1080, 2160].map(|h| closest(size_for(h, 75))), [48, 96]);
        assert_eq!(closest(size_for(1080, 50)), 32);
        assert_eq!(closest(size_for(2160, 200)), 256);
    }

    #[test]
    fn the_artwork_is_complete() {
        for size in [1, 32, 50, 64, 128, 200, 256, 1000] {
            let image = best_image(POINTER, size).unwrap();
            // Two numbers for the hot spot, then the size and the width from the header of the bitmap.
            assert_eq!(image[4..8], 40_u32.to_le_bytes());
            let width = u32::from_le_bytes(image[8..12].try_into().unwrap());
            assert!(width >= size.min(256));
            let hot_spot = u16::from_le_bytes([image[0], image[1]]);
            assert!(
                u32::from(hot_spot) < width / 4,
                "the tip is at the top left"
            );
            Cursor::load(size.min(256)).unwrap();
        }
    }

    #[test]
    fn damaged_files_are_refused() {
        assert_eq!(best_image(&[], 64), None);
        for length in [5, 6, 20, 1000] {
            assert_eq!(best_image(&POINTER[..length], 64), None);
        }
    }
}
