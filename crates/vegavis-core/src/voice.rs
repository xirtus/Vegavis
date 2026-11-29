// SPDX-License-Identifier: GPL-3.0-only
//! Voice: speak a question, hear the answer. Speech goes through any provider with
//! the OpenAI audio API (`/audio/transcriptions` for speech to text, `/audio/speech`
//! for text to speech: OpenAI, Groq, a local whisper.cpp or Speaches server, LM
//! Studio, Zebra later). The program records the microphone (Bell, 48 kHz stereo) and
//! plays the answer; this module turns sound into requests and answers back into sound.
use crate::json::{self, obj, Value};
use alloc::{format, string::String, vec::Vec};

/// The rate speech is sent at: what speech models use, and a third of the upload.
pub const SPEECH_HZ: u32 = 16_000;

/// 48 kHz stereo frames as 16 kHz mono (averaged channels, a 3-tap average before
/// keeping every third sample, so the drop doesn't alias).
pub fn to_speech(frames: &[[i16; 2]]) -> Vec<i16> {
    let mono: Vec<i32> = frames.iter().map(|f| (i32::from(f[0]) + i32::from(f[1])) / 2).collect();
    mono.chunks(3).map(|c| (c.iter().sum::<i32>() / c.len() as i32) as i16).collect()
}

/// A WAV file of 16-bit mono samples.
pub fn wav(samples: &[i16], hz: u32) -> Vec<u8> {
    let data = samples.len() as u32 * 2;
    let mut w = Vec::with_capacity(44 + data as usize);
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + data).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes()); // PCM
    w.extend_from_slice(&1u16.to_le_bytes()); // mono
    w.extend_from_slice(&hz.to_le_bytes());
    w.extend_from_slice(&(hz * 2).to_le_bytes());
    w.extend_from_slice(&2u16.to_le_bytes());
    w.extend_from_slice(&16u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&data.to_le_bytes());
    for s in samples { w.extend_from_slice(&s.to_le_bytes()); }
    w
}

/// A WAV file's 16-bit samples as stereo frames, and its rate (mono is doubled).
pub fn read_wav(bytes: &[u8]) -> Result<(Vec<[i16; 2]>, u32), String> {
    if bytes.len() < 12 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WAVE" { return Err("The speech isn't a WAV file.".into()); }
    let u16_at = |i: usize| u16::from_le_bytes([bytes[i], bytes[i + 1]]);
    let u32_at = |i: usize| u32::from_le_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]);
    let (mut at, mut channels, mut hz, mut bits) = (12, 0u16, 0u32, 0u16);
    while at + 8 <= bytes.len() {
        let (id, len) = (&bytes[at..at + 4], u32_at(at + 4) as usize);
        let body = at + 8;
        if id == b"fmt " && body + 16 <= bytes.len() {
            channels = u16_at(body + 2);
            hz = u32_at(body + 4);
            bits = u16_at(body + 14);
        } else if id == b"data" {
            if bits != 16 || !(1..=2).contains(&channels) { return Err(format!("The speech is {bits}-bit, {channels} channels; Vegavis plays 16-bit mono or stereo.")); }
            // Streamed WAVs say 0 or 0xFFFFFFFF: take what is there.
            let end = if len == 0 || body + len > bytes.len() { bytes.len() } else { body + len };
            let samples: Vec<i16> = bytes[body..end].chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect();
            let frames = if channels == 1 { samples.iter().map(|&s| [s, s]).collect() } else { samples.chunks_exact(2).map(|c| [c[0], c[1]]).collect() };
            return Ok((frames, hz));
        }
        at = body + len + (len & 1);
    }
    Err("The WAV file has no sound in it.".into())
}

/// The boundary between the parts of an upload.
pub const BOUNDARY: &str = "vegavis-voice-7f3a9c";

/// A `multipart/form-data` body for `/audio/transcriptions`: the recording and the
/// model, and the language when the person set one.
pub fn transcription_body(wav: &[u8], model: &str, language: &str) -> Vec<u8> {
    let mut b = Vec::new();
    let field = |b: &mut Vec<u8>, name: &str, value: &str| {
        b.extend_from_slice(format!("--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n").as_bytes());
    };
    field(&mut b, "model", model);
    field(&mut b, "response_format", "json");
    if !language.is_empty() { field(&mut b, "language", language); }
    b.extend_from_slice(format!("--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"question.wav\"\r\nContent-Type: audio/wav\r\n\r\n").as_bytes());
    b.extend_from_slice(wav);
    b.extend_from_slice(format!("\r\n--{BOUNDARY}--\r\n").as_bytes());
    b
}

pub fn content_type() -> String { format!("multipart/form-data; boundary={BOUNDARY}") }

/// The text of a transcription answer (`{"text": ...}`, or plain text).
pub fn transcript(status: u16, body: &str) -> Result<String, String> {
    let v = json::parse(body.trim()).ok();
    if status >= 400 {
        let msg = v.as_ref().and_then(|v| v.get("error")).map(|e| e.get("message").and_then(Value::as_str).map(String::from).unwrap_or_else(|| e.as_str().map(String::from).unwrap_or_else(|| e.to_json()))).unwrap_or_else(|| body.trim().into());
        return Err(format!("Speech to text failed ({status}): {msg}"));
    }
    let text = match &v { Some(v) => v.str_of("text").into(), None => String::from(body.trim()) };
    Ok(text.trim().into())
}

/// The JSON body of `/audio/speech`: WAV back, so it plays without a decoder.
pub fn speech_body(text: &str, model: &str, voice: &str) -> String {
    obj([("model", model.into()), ("input", text.into()), ("voice", (if voice.is_empty() { "alloy" } else { voice }).into()), ("response_format", "wav".into())]).to_json()
}

/// What of an answer is worth saying aloud: the words, without code blocks, links'
/// addresses and Markdown marks; at most `max` characters, ending at a sentence.
pub fn speakable(markdown: &str, max: usize) -> String {
    let mut out = String::new();
    let mut code = false;
    for line in markdown.lines() {
        if line.trim_start().starts_with("```") { code = !code; if code { out.push_str("(code) "); } continue; }
        if code { continue; }
        let l = line.trim().trim_start_matches(['#', '>', '-', '*', '+']).trim();
        // [text](url) says only the text.
        let mut s = String::new();
        let mut rest = l;
        while let Some(i) = rest.find("](") {
            let (before, after) = rest.split_at(i);
            s.push_str(&before.replace('[', ""));
            rest = after[2..].split_once(')').map_or("", |(_, r)| r);
        }
        s.push_str(rest);
        let s = s.replace(['*', '_', '`'], "");
        if !s.is_empty() { out.push_str(&s); out.push(' '); }
    }
    let out = out.split_whitespace().collect::<Vec<_>>().join(" ");
    if out.chars().count() <= max { return out; }
    let cut: String = out.chars().take(max).collect();
    match cut.rfind(['.', '!', '?']) { Some(i) if i > max / 3 => String::from(&cut[..=i]), _ => format!("{cut}\u{2026}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sound_and_requests() {
        let frames: Vec<[i16; 2]> = (0..4800).map(|i| { let s = ((i % 48) as i16 - 24) * 100; [s, s] }).collect();
        let speech = to_speech(&frames);
        assert_eq!(speech.len(), 1600);
        let w = wav(&speech, SPEECH_HZ);
        assert_eq!((w.len(), &w[..4], &w[8..12]), (44 + 3200, &b"RIFF"[..], &b"WAVE"[..]));
        let (back, hz) = read_wav(&w).unwrap();
        assert_eq!((back.len(), hz, back[5]), (1600, SPEECH_HZ, [speech[5], speech[5]]));
        assert!(read_wav(b"nope").is_err());

        let body = transcription_body(&w, "whisper-large-v3", "en");
        let text = String::from_utf8_lossy(&body);
        assert!(text.contains("name=\"model\"\r\n\r\nwhisper-large-v3") && text.contains("filename=\"question.wav\"") && text.ends_with(&format!("--{BOUNDARY}--\r\n")));
        assert_eq!(transcript(200, r#"{"text":" What's the weather? "}"#), Ok("What's the weather?".into()));
        assert!(transcript(401, r#"{"error":{"message":"Invalid API key"}}"#).unwrap_err().contains("Invalid API key"));
        assert!(speech_body("Hi", "tts-1", "").contains("\"voice\":\"alloy\""));
        assert_eq!(speakable("## Result\n15% of **2,340** is [351](https://x.org).\n```\ncode\n```\n- done", 200), "Result 15% of 2,340 is 351. (code) done");
        assert_eq!(speakable("One. Two. Three is long", 12), "One. Two.");
    }
}
