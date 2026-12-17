//! VideoToolbox can omit the VUI even with AllowFrameReordering=false.
//! A receiver waiting for more pictures before releasing the very first IDR
//! would then deadlock with the screen sender waiting for that picture's ACK.

const START: [u8; 4] = [0, 0, 0, 1];

pub(super) fn copy_packet(packet: &[u8]) -> Vec<u8> {
    let Some((sps, tail)) = leading_sps(packet) else {
        return packet.to_vec();
    };
    let Some(replacement) = restrict_reordering(sps) else {
        return packet.to_vec();
    };
    let mut data = Vec::with_capacity(START.len() + replacement.len() + tail.len());
    data.extend_from_slice(&START);
    data.extend_from_slice(&replacement);
    data.extend_from_slice(tail);
    data
}

// The native callback prepends the parameter sets with four-byte start codes.
// Only handle the small, unescaped Constrained Baseline SPS emitted by VT.
fn leading_sps(packet: &[u8]) -> Option<(&[u8], &[u8])> {
    let bytes = packet.strip_prefix(&START)?;
    if bytes.first()? & 0x9f != 7 || bytes.get(1..3)? != [66, 0xc0] {
        return None;
    }
    let end = bytes.windows(4).take(65).position(|w| w == START)?;
    let (sps, tail) = bytes.split_at(end);
    (!sps.windows(3).any(|w| w == [0, 0, 3])).then_some((sps, tail))
}

fn ue(bits: &mut std::iter::Copied<std::slice::Iter<'_, u8>>) -> Option<u32> {
    let zeros = bits.position(|b| b != 0)?;
    if zeros > 16 {
        return None;
    }
    let mut value = 1;
    for _ in 0..zeros {
        value = (value << 1) | u32::from(bits.next()?);
    }
    Some(value - 1)
}

fn restrict_reordering(sps: &[u8]) -> Option<Vec<u8>> {
    let mut bits: Vec<_> = sps
        .iter()
        .flat_map(|b| (0..8).rev().map(move |i| (b >> i) & 1))
        .collect();
    let mut fields = bits.get(32..)?.iter().copied();
    ue(&mut fields)?; // sps id
    ue(&mut fields)?; // log2_max_frame_num_minus4
    match ue(&mut fields)? {
        0 => {
            ue(&mut fields)?;
        }
        2 => {}
        _ => return None,
    }
    let refs = ue(&mut fields)?;
    if !(1..=16).contains(&refs) {
        return None;
    }
    fields.next()?; // frame_num gaps
    ue(&mut fields)?; // width
    ue(&mut fields)?; // height
    if fields.next()? != 1 {
        return None; // progressive only
    }
    fields.next()?; // direct_8x8_inference_flag
    if fields.next()? != 0 {
        for _ in 0..4 {
            ue(&mut fields)?;
        }
    }
    let pos = bits.len() - fields.len();
    // Never replace an existing VUI (including color and timing metadata).
    if fields.next()? != 0 || fields.next()? != 1 || fields.len() > 7 || fields.any(|b| b != 0) {
        return None;
    }
    bits.truncate(pos);
    // H.264 E.1.1: VUI present, only bitstream_restriction_flag set,
    // motion_vectors_over_pic_boundaries_flag set. Retain default bounds
    // except for zero reordered pictures and the encoder's reference count.
    bits.extend([1, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1]);
    for value in [2, 1, 16, 16, 0, refs] {
        let code = value + 1;
        let n = code.ilog2();
        bits.extend(std::iter::repeat_n(0, n as usize));
        bits.extend((0..=n).rev().map(|i| ((code >> i) & 1) as u8));
    }
    bits.push(1);
    bits.resize(bits.len().next_multiple_of(8), 0);
    let mut bytes = Vec::with_capacity(bits.len() / 8);
    for group in bits.as_chunks::<8>().0 {
        let byte = group.iter().fold(0, |v, bit| (v << 1) | bit);
        if byte <= 3 && bytes.ends_with(&[0, 0]) {
            bytes.push(3);
        }
        bytes.push(byte);
    }
    Some(bytes)
}
