import { useCallback, useEffect, useMemo } from 'react'
import { shallowEqual } from 'react-redux'
import { Mic, Square } from 'lucide-react'
import { useAppSelector } from '../../../../store/hooks'
import { selectAiSettings } from '../../../../features/preferences/preferencesSelectors'
import { selectActiveLibrary } from '../../../../features/library/librarySelectors'
import { meetingAiSettings } from '../../../../services/meeting/meetingService'
import type { MeetingFilter } from '../../../../services/meeting/meetingTypes'
import { useVoiceTranscription } from '../chat/useVoiceTranscription'
import { useMeetingSnapshot } from '../meeting/useMeetingSnapshot'
import { useFollowMeetingSession } from '../meeting/useFollowMeetingSession'
import { formatClock } from '../meeting/meetingDisplay'

const MEETING_MAX_DURATION_SECONDS = 12 * 60 * 60
const NO_FILTER: MeetingFilter = { query: '', speakerId: null }
// The meeting keeps its transcript in the backend, as in the Meeting view.
const NO_DRAFT = ''
const ignoreDraft = () => undefined

interface HomeRecordButtonProps {
  /** Shows the Meeting view, where the recording goes on. */
  onOpenMeeting: () => void
  /** Phone board: «Grabar reunión», a taller button and, while recording, a
   *  pill over the bottom of the view that stays in sight when it scrolls. */
  phone?: boolean
}

/**
 * «Grabar» starts a meeting with the Meeting view's defaults (microphone and,
 * where supported, the system audio). The session belongs to the backend:
 * it keeps recording when Home closes and the Meeting view follows it.
 */
export function HomeRecordButton({ onOpenMeeting, phone = false }: HomeRecordButtonProps) {
  const aiPreferences = useAppSelector(selectAiSettings, shallowEqual)
  const libraryId = useAppSelector(selectActiveLibrary)?.id ?? null
  const meetingOptions = useMemo(
    () => ({ liveAnswers: false, settings: meetingAiSettings(aiPreferences), libraryId }),
    [aiPreferences, libraryId],
  )
  const voice = useVoiceTranscription({
    draft: NO_DRAFT,
    setDraft: ignoreDraft,
    maxDurationSeconds: MEETING_MAX_DURATION_SECONDS,
    captureMicrophone: true,
    captureSystemAudio: true,
    expectedSpeakers: null,
    meeting: meetingOptions,
  })
  const { snapshot, refresh: refreshSnapshot } = useMeetingSnapshot(NO_FILTER)
  const status = voice.state.status

  // A meeting that is recording elsewhere is followed here too.
  const liveId = snapshot?.status === 'live' ? snapshot.id : null
  useFollowMeetingSession(voice.attach, liveId, status, refreshSnapshot)

  const isRecording = status === 'recording' || status === 'paused'
  const hasUnsavedMeeting = snapshot?.status === 'completed' && !snapshot.savedNotePath
  const canStart = voice.isModelReady && status !== 'preparing' && !liveId && snapshot?.status !== 'processing' && !hasUnsavedMeeting
  const startVoice = voice.start
  const start = useCallback(() => {
    if (canStart) void startVoice()
  }, [canStart, startVoice])

  useEffect(() => {
    if (isRecording) return undefined
    const startOnShortcut = (event: KeyboardEvent) => {
      if (!event.ctrlKey || !event.shiftKey || event.altKey || event.metaKey || event.key.toLowerCase() !== 'r') return
      event.preventDefault()
      start()
    }
    window.addEventListener('keydown', startOnShortcut)
    return () => window.removeEventListener('keydown', startOnShortcut)
  }, [isRecording, start])

  const buttonClass = phone ? 'home-button home-button--phone' : 'home-button home-button--tall'
  const iconSize = phone ? 16 : 15
  if (isRecording) {
    const clock = formatClock(voice.state.status === 'recording' || voice.state.status === 'paused' ? voice.state.elapsedMs : 0)
    const stop = () => void voice.stop()
    return (
      <>
        <button type="button" className={`${buttonClass} home-button--recording`} onClick={stop}>
          <Square size={12} fill="currentColor" strokeWidth={0} aria-hidden="true" />
          Detener · <span className="home-mono">{clock}</span>
        </button>
        {/* Out of the flow: placed against the view, not the scrolled list. */}
        {phone ? (
          <div className="home-rec-pill" role="status">
            <span className="home-rec-pill__dot" aria-hidden="true" />
            <span>Grabando · <span className="home-mono" aria-hidden="true">{clock}</span></span>
            <button type="button" className="home-button home-button--recording home-rec-pill__stop" onClick={stop}>Detener</button>
          </div>
        ) : null}
      </>
    )
  }
  if (status === 'finalizing' || snapshot?.status === 'processing') {
    return (
      <button type="button" className={buttonClass} onClick={onOpenMeeting}>
        <Mic size={iconSize} strokeWidth={1.75} aria-hidden="true" />
        Procesando…
      </button>
    )
  }
  // A new recording replaces the meeting; one not saved yet is decided in Meeting.
  if (hasUnsavedMeeting) {
    return (
      <button type="button" className={buttonClass} onClick={onOpenMeeting}>
        <Mic size={iconSize} strokeWidth={1.75} aria-hidden="true" />
        Reunión sin guardar
      </button>
    )
  }
  const error = status === 'error' ? voice.state.error.message : voice.modelPreparationError
  return (
    <button
      type="button"
      className={buttonClass}
      title={error ?? 'Grabar reunión (Ctrl+Shift+R)'}
      disabled={!canStart}
      onClick={start}
    >
      <Mic size={iconSize} strokeWidth={1.75} aria-hidden="true" />
      {phone ? 'Grabar reunión' : 'Grabar'}
    </button>
  )
}
