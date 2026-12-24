//! Opens Office files, which are packed like a zip, without letting them fill the memory.

use calamine::{open_workbook_auto_from_rs, Data, Sheets};
use std::io::{Cursor, Read};
use zip::ZipArchive;

const MOST_UNPACKED: u64 = 100_000_000;
pub const MOST_CELLS: usize = 1_000_000;

pub fn unpack(bytes: &[u8]) -> Result<ZipArchive<Cursor<&[u8]>>, String> {
    ZipArchive::new(Cursor::new(bytes)).map_err(|_| "This file is damaged, or it has a password".into())
}

pub fn entry(zip: &mut ZipArchive<Cursor<&[u8]>>, name: &str) -> Result<String, String> {
    let file = zip.by_name(name).map_err(|_| "This file has no text where it should be")?;
    let mut out = String::new();
    // The size a file claims can be a lie.
    let size = file.take(MOST_UNPACKED).read_to_string(&mut out).map_err(|_| "This file is damaged")?;
    if size as u64 == MOST_UNPACKED { return Err("This file is too large".into()) }
    Ok(out)
}

/// An Excel file or another table with sheets.
pub fn book(bytes: &[u8]) -> Result<Sheets<Cursor<&[u8]>>, String> {
    if let Ok(mut zip) = unpack(bytes) {
        let size = (0..zip.len()).filter_map(|i| zip.by_index_raw(i).ok().map(|f| f.size())).fold(0, u64::saturating_add);
        if size > MOST_UNPACKED { return Err("This file is too large".into()) }
    }
    open_workbook_auto_from_rs(Cursor::new(bytes)).map_err(|_| "This Excel file can't be opened. It may be damaged or have a password".into())
}

pub fn cell(cell: &Data) -> String {
    match cell {
        Data::DateTime(time) if !time.is_duration() => {
            let (year, month, day, hour, minute, ..) = time.to_ymd_hms_milli();
            if time.as_f64() < 1.0 { format!("{hour:02}:{minute:02}") } else { format!("{year:04}-{month:02}-{day:02}") }
        }
        other => other.to_string().split_whitespace().collect::<Vec<_>>().join(" "),
    }
}
