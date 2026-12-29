//! What the dictation worker's events do to the HUD, the Caps Lock light, and
//! the activity log.

use color_eyre::Result;

use super::DictationSink;
use crate::desktop::events::{DictationPhase, EventLog, VoiceEvent, VoiceState, now_ms};
use crate::dictation::indicator::DictationIndicatorEvent;
use crate::feedback::{self, Tone};
use crate::parakeet::{
    DictationJobStage, DictationWorker, PasteKind, TranscriptionTarget, WorkerEvent,
};

/// Reports one finished stage of the dictation worker's work.
pub(super) fn handle_dictation_event(
    event: WorkerEvent,
    events: &mut EventLog,
    indicator: DictationSink<'_>,
) -> Result<()> {
    match event {
        WorkerEvent::Completed {
            job_id,
            result: Ok(text),
            ..
        } if text.trim().is_empty() => {
            events.dictation(DictationPhase::Discarded, "")?;
            indicator.send(DictationIndicatorEvent::JobCompleted {
                job_id: job_id.value(),
            });
        }
        WorkerEvent::Completed {
            job_id,
            target,
            result: Ok(text),
            processing,
        } => {
            let phase = match target {
                TranscriptionTarget::Paste
                | TranscriptionTarget::CopyOnlyPaste
                | TranscriptionTarget::RawCopyOnlyPaste
                | TranscriptionTarget::RawPaste => DictationPhase::Pasted,
                TranscriptionTarget::Print
                | TranscriptionTarget::RawPrint
                | TranscriptionTarget::Translate => DictationPhase::Printed,
                TranscriptionTarget::Service => return Ok(()),
            };
            feedback::play(Tone::DictationDone);
            if matches!(target, TranscriptionTarget::Translate) {
                events.dictation(phase, "")?;
            } else {
                events.processed_dictation(phase, text, processing)?;
            }
            indicator.send(DictationIndicatorEvent::JobCompleted {
                job_id: job_id.value(),
            });
        }
        WorkerEvent::Completed {
            job_id,
            result: Err(error),
            ..
        } => {
            tracing::error!(%error, "dictation failed");
            feedback::play(Tone::Error);
            events.dictation(DictationPhase::Failed(error.clone()), "")?;
            indicator.send(DictationIndicatorEvent::JobFailed {
                job_id: job_id.value(),
                message: Some(error),
            });
        }
        WorkerEvent::Stage { job_id, stage } => {
            indicator.send(match stage {
                DictationJobStage::Transcribing => DictationIndicatorEvent::Transcribing {
                    job_id: job_id.value(),
                },
                DictationJobStage::Processing => DictationIndicatorEvent::Processing {
                    job_id: job_id.value(),
                },
            });
        }
        WorkerEvent::ModelFailed(error) => {
            tracing::error!(%error, "dictation failed");
            feedback::play(Tone::Error);
            events.dictation(DictationPhase::Failed(error.clone()), "")?;
            indicator.send(DictationIndicatorEvent::Failed {
                message: Some(error),
            });
        }
        WorkerEvent::Pasted {
            kind,
            result: Ok(text),
        } => {
            let phase = match kind {
                PasteKind::LastTranscript => DictationPhase::Repasted,
            };
            events.dictation(phase, text)?;
        }
        WorkerEvent::Pasted {
            result: Err(error), ..
        } => {
            feedback::play(Tone::Error);
            if crate::paste::refused_by_macos(&error)
                || crate::paste::aculux_notice(&error).is_some()
            {
                // Paste Last has no capture job. Its refusal is a note, never
                // a completion or failure of whichever capture is now active.
                indicator.send(DictationIndicatorEvent::Note {
                    message: error.clone(),
                });
            }
            events.dictation(DictationPhase::Failed(error), "")?;
        }
    }
    Ok(())
}

/// Emits the listener's voice state for the HUD and Activity.
pub(super) fn emit_state(events: &mut EventLog, suppressed: bool, device: &str) -> Result<()> {
    emit_voice_state(events, suppressed, false, device)
}

pub(super) fn emit_engine_state(
    events: &mut EventLog,
    capturing: bool,
    worker: &DictationWorker,
    device: &str,
) -> Result<()> {
    emit_voice_state(events, capturing, worker.is_busy(), device)
}

fn emit_voice_state(
    events: &mut EventLog,
    capturing: bool,
    transcribing: bool,
    device: &str,
) -> Result<()> {
    events.emit(&VoiceEvent::State {
        timestamp_ms: now_ms(),
        state: if capturing {
            VoiceState::Dictating
        } else if transcribing {
            VoiceState::Transcribing
        } else {
            VoiceState::Listening
        },
        device: device.into(),
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn late_paste_last_refusal_is_a_note_not_a_capture_failure() {
        let caps_lock = crate::caps_lock_dictation::CapsLockDictation::for_test();
        let (indicator, notices) = crate::dictation::indicator::channel();
        let mut model = crate::dictation::indicator::IndicatorModel::new(
            crate::rune_hud::dot_scope::Tuning::default(),
            std::time::Instant::now(),
        );
        let path = std::env::temp_dir().join(format!(
            "hen-paste-last-hud-{}-{}.ndjson",
            std::process::id(),
            now_ms()
        ));
        let mut events = EventLog::create(&path).unwrap();
        let refused = crate::paste::ACULUX_REJECTED.to_owned();

        model.handle(
            DictationIndicatorEvent::Started,
            std::time::Instant::now(),
            false,
        );
        handle_dictation_event(
            WorkerEvent::Pasted {
                kind: PasteKind::LastTranscript,
                result: Err(refused.clone()),
            },
            &mut events,
            DictationSink {
                hud: Some(&indicator),
                caps_lock: &caps_lock,
            },
        )
        .unwrap();

        let note = notices.try_recv().unwrap();
        assert!(matches!(
            &note,
            DictationIndicatorEvent::Note { message } if message == &refused
        ));
        model.handle(note, std::time::Instant::now(), false);
        assert!(model.recording());

        drop(events);
        let _ = std::fs::remove_file(path);
    }
}
