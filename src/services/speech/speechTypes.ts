import type { MeetingAiContext } from '../meeting/meetingTypes'

export type SpeechPermissionState = 'granted' | 'denied' | 'prompt' | 'unavailable'

export type SpeechUnavailableReason =
  | 'not-integrated'
  | 'unsupported-platform'
  | 'unsupported-architecture'

export interface SpeechCapabilities {
  supported: boolean
  platform: 'windows' | 'android' | 'linux' | 'other'
  architecture: string
  permission: SpeechPermissionState
  asrModelInstalled: boolean
  diarizationModelInstalled: boolean
  unavailableReason: SpeechUnavailableReason | null
  /** The computer audio can be captured (Windows and Linux). */
  systemAudioSupported: boolean
}

export interface SpeechTranscriptSegment {
  id: string
  startMs: number
  endMs: number
  speakerId: string | null
  text: string
  isFinal: boolean
}

export interface DiarizedTranscript {
  text: string
  segments: SpeechTranscriptSegment[]
  speakerCount: number
  /** Text labelled by speaker (`Hablante N:`), composed by the backend. */
  formattedText: string
}

export type SpeechErrorCode =
  | 'permission-denied'
  | 'microphone-unavailable'
  | 'model-not-installed'
  | 'model-invalid'
  | 'unsupported-platform'
  | 'resource-limit'
  | 'cancelled'
  | 'internal'

export interface SpeechError {
  code: SpeechErrorCode
  message: string
}

/** `second-pass` replaces `assigning-turns` where the backend transcribes the recording again (a GPU). */
export type SpeechFinalizingStage = 'transcribing' | 'detecting-speakers' | 'assigning-turns' | 'second-pass'

export type SpeechSessionState =
  | { status: 'idle' }
  | { status: 'preparing'; progress?: number }
  | { status: 'recording'; elapsedMs: number; hasSpeech: boolean }
  | { status: 'paused'; elapsedMs: number }
  | { status: 'finalizing'; progress?: number; stage?: SpeechFinalizingStage }
  | { status: 'completed'; transcript: DiarizedTranscript }
  | { status: 'error'; error: SpeechError }

export interface SpeechSessionEvent {
  sessionId: string
  state: SpeechSessionState
}

export interface SpeechPartialEvent {
  sessionId: string
  confirmedText: string
  partialText: string
}

export interface SpeechSegmentsEvent {
  sessionId: string
  transcript: DiarizedTranscript
}

/** Loudness from 0 to 1 of each open source of a capture; `null` when closed. */
export interface SpeechLevelsEvent {
  sessionId: string
  microphone: number | null
  system: number | null
}

export interface MeetingSessionOptions {
  liveAnswers: boolean
  /** Notas IA starts on. */
  aiNotes?: boolean
  /** Provider preferences for the live answers and Notas IA. */
  settings: unknown
  /** The part of the library the meeting's AI consults; none when missing. */
  aiContext?: MeetingAiContext | null
  /** The library open in the window: Rust reads its `words.md` for every AI pass of the meeting. */
  libraryId?: string | null
}

export interface StartSpeechSessionInput {
  language: string
  diarizationEnabled: boolean
  maxDurationSeconds: number
  captureSystemAudio?: boolean
  captureMicrophone?: boolean
  /** Speakers the diarization must find; missing lets it decide. */
  expectedSpeakers?: number
  /** The session records a Meeting. */
  meeting?: MeetingSessionOptions
}

export interface StartSpeechSessionResult {
  sessionId: string
}

export interface SpeechModelFileStatus {
  relativePath: string
  expectedBytes: number
  installed: boolean
  valid: boolean
}

export interface SpeechModelProfileStatus {
  profileId: string
  language: string
  ready: boolean
  asrReady: boolean
  diarizationReady: boolean
  files: SpeechModelFileStatus[]
}

export interface SpeechModelStatus {
  schemaVersion: number
  profiles: SpeechModelProfileStatus[]
}

export interface SpeechAudioInputStatus {
  supported: boolean
  available: boolean
  deviceLabel: string | null
  sampleRate: number | null
  channels: number | null
  errorMessage: string | null
}

export interface SherpaRuntimeStatus {
  supported: boolean
  installed: boolean
  compatible: boolean
  expectedVersion: string
  runtimeVersion: string | null
  onnxRuntimeVersion: string | null
  errorMessage: string | null
}
