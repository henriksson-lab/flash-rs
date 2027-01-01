//! Port of read_util.c.

use std::{ffi::c_char, io};

use crate::read::Read;
use crate::util::invalid_data;

const CANONICAL_ASCII_TAB: [u8; 256] = {
    let mut tab = [b'N'; 256];
    let mut i = 0;
    while i < 4 {
        let base = b"ACGT"[i];
        tab[base as usize] = base;
        tab[(base + (b'a' - b'A')) as usize] = base;
        i += 1;
    }
    tab
};

const COMPLEMENT_TAB: [u8; 256] = {
    let mut tab = [b'N'; 256];
    tab[b'A' as usize] = b'T';
    tab[b'C' as usize] = b'G';
    tab[b'G' as usize] = b'C';
    tab[b'T' as usize] = b'A';
    tab
};

fn canonical_ascii_char(c: u8) -> u8 {
    CANONICAL_ASCII_TAB[c as usize]
}

fn complement(c: u8) -> u8 {
    COMPLEMENT_TAB[c as usize]
}

fn identity_mapping(c: u8) -> u8 {
    c
}

fn reverse_with_mapping(bytes: &mut [u8], map_char: impl Fn(u8) -> u8) {
    for left in 0..bytes.len().div_ceil(2) {
        let right = bytes.len() - 1 - left;
        let first = bytes[left];
        bytes[left] = map_char(bytes[right]);
        bytes[right] = map_char(first);
    }
}

pub fn reverse_complement(read: &mut Read) {
    reverse_with_mapping(&mut read.seq, complement);
    reverse_with_mapping(&mut read.qual, identity_mapping);
}

fn is_space(c: u8) -> bool {
    c.is_ascii_whitespace() || c == 0x0b
}

fn trim(bytes: &mut Vec<u8>) {
    while bytes.last().is_some_and(|&c| is_space(c)) {
        bytes.pop();
    }
}

pub fn clean_read(read: &mut Read, phred_offset: u8, name: &str, line_no: u64) -> io::Result<()> {
    trim(&mut read.seq);
    trim(&mut read.tag);
    trim(&mut read.qual);
    if read.seq.len() != read.qual.len() {
        return Err(invalid_data(format!(
            "Qual string length ({}) not the same as sequence length ({}) (file \"{name}\", near line {line_no})",
            read.qual.len(), read.seq.len()
        )));
    }
    for base in &mut read.seq {
        if is_space(*base) {
            return Err(invalid_data(format!(
                "Invalid sequence string: contains whitespace (file \"{name}\", near line {line_no})"
            )));
        }
        *base = canonical_ascii_char(*base);
    }
    if phred_offset > 0 {
        for quality in &mut read.qual {
            if i32::from(*quality as c_char) < i32::from(phred_offset) {
                return Err(invalid_data(format!(
                    "Qual string contains character under phred_offset = {phred_offset} (file \"{name}\", near line {line_no})"
                )));
            }
            *quality -= phred_offset;
        }
    }
    Ok(())
}

pub fn clean_read_for_write(read: &mut Read, phred_offset: u8) {
    for quality in &mut read.qual {
        *quality = quality.saturating_add(phred_offset);
    }
}

pub fn copy_tag(to: &mut Read, from: &Read) {
    to.tag.clone_from(&from.tag);
}

pub fn get_combined_tag(read_1: &Read, _read_2: &Read, combined: &mut Read) {
    copy_tag(combined, read_1);
    if let Some(position) = memchr::memrchr(b'/', &combined.tag) {
        if combined.tag.get(position + 2) == Some(&b'#') && combined.tag[position + 1] != 0 {
            let barcode = position + 2;
            let end = memchr::memchr(0, &combined.tag[barcode..])
                .map_or(combined.tag.len(), |length| barcode + length);
            combined.tag.copy_within(barcode..end, position);
            combined.tag.truncate(end - 2);
        } else {
            combined.tag.truncate(position);
        }
    }
}
