/**
 * Remote audio/video stream classification and dedicated stereo music transceiver adoption
 * extracted from `VoiceRtcManager`.
 */

import {
  applySinkId,
  attachRemoteMusicAnalyser,
  startMusicWebAudioFallback,
  teardownMusicAnalyser,
  teardownMusicWebAudioFallback,
} from './voiceRtcAudio';
import {
  applyMusicEncoderParams,
  applyMusicReceiverJitterBuffer,
  isTransceiverReceiving,
} from './voiceRtcSdp';
import { PeerSlot } from './voiceRtcTypes';

export interface RemoteAudioReclassifyContext {
  isWatchingScreen: boolean;
  listenedMusicHostId: string | null;
  deafened: boolean;
  musicMuted: boolean;
  musicVolume: number;
  peerVolumePercent: number;
  audioOutputId: string | undefined;
  ensureAudioContext: () => AudioContext | null;
}

export function adoptRemoteMusicTransceiver(
  slot: PeerSlot,
  localMusicStream: MediaStream | null,
): void {
  const trs = slot.pc.getTransceivers();
  const audioTrs = trs.filter(
    (tr) => tr.sender.track?.kind === 'audio' || tr.receiver.track?.kind === 'audio',
  );
  if (audioTrs.length < 2) return;

  const micTr =
    audioTrs.find((tr) => slot.micSender && tr.sender === slot.micSender) ?? audioTrs[0];
  const screenAudioTr = audioTrs.find(
    (tr) => slot.screenAudioSender && tr.sender === slot.screenAudioSender,
  );

  const existing =
    slot.musicTransceiver && slot.musicTransceiver.currentDirection !== 'stopped'
      ? slot.musicTransceiver
      : null;
  const picked =
    existing ??
    audioTrs.find(
      (tr) =>
        tr !== micTr &&
        tr !== screenAudioTr &&
        tr.currentDirection !== 'stopped' &&
        ((slot.remoteMeta?.musicAudioMid && tr.mid === slot.remoteMeta.musicAudioMid) ||
          tr.mid !== slot.remoteMeta?.screenAudioMid),
    ) ??
    null;

  if (!picked) return;
  slot.musicTransceiver = picked;
  slot.musicSender = picked.sender;
  applyMusicReceiverJitterBuffer(picked.receiver);
  if (picked.direction !== 'sendrecv' && picked.currentDirection !== 'stopped') {
    try {
      picked.direction = 'sendrecv';
    } catch {
      // Ignore if browser locks transceiver direction in current state.
    }
  }
  if (slot.listeningMyMusic && localMusicStream && !picked.sender.track) {
    const liveMusic = localMusicStream.getAudioTracks().find((t) => t.readyState === 'live');
    if (liveMusic) {
      void picked.sender.replaceTrack(liveMusic).catch(() => {});
      applyMusicEncoderParams(picked.sender);
    }
  }
}

export function reclassifyRemoteVideoStreams(
  slot: PeerSlot,
  isWatchingScreen: boolean,
): void {
  let nextCam: MediaStream | null = null;
  let nextScreen: MediaStream | null = null;
  const meta = slot.remoteMeta;

  // Prune ended OR inactive (sender-removed) video tracks so turned-off cameras NEVER linger!
  for (const [tid, entry] of Array.from(slot.remoteVideoTracks.entries())) {
    if (
      entry.track.readyState === 'ended' ||
      !isTransceiverReceiving(slot.pc, tid, entry.mid)
    ) {
      slot.remoteVideoTracks.delete(tid);
    }
  }

  const entries = Array.from(slot.remoteVideoTracks.values());
  const usedTrackIds = new Set<string>();

  const reuseOrCreate = (
    existing: MediaStream | null,
    track: MediaStreamTrack,
  ): MediaStream => {
    if (existing && existing.getVideoTracks().some((t) => t.id === track.id)) {
      return existing;
    }
    return new MediaStream([track]);
  };

  const cameraAllowed = !meta || meta.hasCamera;
  const screenAllowed = isWatchingScreen && (!meta || meta.hasScreen);

  if (meta) {
    for (const { track, streamId, mid } of entries) {
      const matchesScreen =
        meta.hasScreen &&
        ((meta.screenMid && mid && mid === meta.screenMid) ||
          (meta.screenStreamId && streamId && streamId === meta.screenStreamId) ||
          (meta.screenTrackId && track.id === meta.screenTrackId));
      const matchesCam =
        meta.hasCamera &&
        ((meta.cameraMid && mid && mid === meta.cameraMid) ||
          (meta.cameraStreamId && streamId && streamId === meta.cameraStreamId) ||
          (meta.cameraTrackId && track.id === meta.cameraTrackId));

      if (matchesScreen && !nextScreen) {
        usedTrackIds.add(track.id);
        if (screenAllowed) {
          nextScreen = reuseOrCreate(slot.screenStream, track);
        }
      } else if (matchesCam && !nextCam) {
        usedTrackIds.add(track.id);
        if (cameraAllowed) {
          nextCam = reuseOrCreate(slot.cameraStream, track);
        }
      }
    }
  }

  // Fallback ONLY for explicitly active kinds (never resurrect camera when meta.hasCamera === false!).
  for (const { track } of entries) {
    if (usedTrackIds.has(track.id)) continue;
    if (track.readyState !== 'live') continue;
    if (screenAllowed && (meta?.hasScreen || slot.remoteScreenAnnounced) && !nextScreen) {
      nextScreen = reuseOrCreate(slot.screenStream, track);
      usedTrackIds.add(track.id);
    } else if (cameraAllowed && !track.muted && !nextCam) {
      nextCam = reuseOrCreate(slot.cameraStream, track);
      usedTrackIds.add(track.id);
    } else if (cameraAllowed && meta?.hasCamera && !nextCam) {
      nextCam = reuseOrCreate(slot.cameraStream, track);
      usedTrackIds.add(track.id);
    }
  }

  slot.cameraStream = cameraAllowed ? nextCam : null;
  slot.screenStream = screenAllowed ? nextScreen : null;
}

export function reclassifyRemoteAudioStreams(
  slot: PeerSlot,
  ctx: RemoteAudioReclassifyContext,
  getLiveState: () => {
    listenedMusicHostId: string | null;
    deafened: boolean;
    musicMuted: boolean;
    musicVolume: number;
  },
): void {
  const meta = slot.remoteMeta;

  // Harvest ALL live remote audio receiver tracks directly from transceivers so no track is
  // ever lost across renegotiations or WebKit `currentDirection` transitions!
  for (const tr of slot.pc.getTransceivers()) {
    const rxTrack = tr.receiver.track;
    if (!rxTrack || rxTrack.kind !== 'audio' || rxTrack.readyState !== 'live') continue;
    const cur = tr.currentDirection;
    if (
      slot.pc.signalingState === 'stable' &&
      (cur === 'inactive' || cur === 'sendonly' || cur === 'stopped')
    ) {
      continue;
    }
    const prevEntry = slot.remoteAudioTracks.get(rxTrack.id);
    slot.remoteAudioTracks.set(rxTrack.id, {
      track: rxTrack,
      streamId: prevEntry?.streamId ?? null,
      mid: tr.mid ?? prevEntry?.mid ?? null,
    });
  }

  for (const [tid, entry] of Array.from(slot.remoteAudioTracks.entries())) {
    if (
      entry.track.readyState === 'ended' ||
      !isTransceiverReceiving(slot.pc, tid, entry.mid)
    ) {
      slot.remoteAudioTracks.delete(tid);
    }
  }

  let micTrack: MediaStreamTrack | null = null;
  let screenAudioTrack: MediaStreamTrack | null = null;
  let musicAudioTrack: MediaStreamTrack | null = null;
  const entries = Array.from(slot.remoteAudioTracks.values());
  const dedicatedMusicMid = slot.musicTransceiver?.mid ?? null;
  const dedicatedMusicRxId = slot.musicTransceiver?.receiver.track?.id ?? null;

  for (const { track, streamId, mid } of entries) {
    const isMusicByMeta =
      Boolean(meta?.hasMusicAudio) &&
      ((meta?.musicAudioMid && mid && mid === meta.musicAudioMid) ||
        (meta?.musicAudioTrackId && track.id === meta.musicAudioTrackId));
    const isMusicByDedicated =
      (dedicatedMusicMid && mid && mid === dedicatedMusicMid) ||
      (dedicatedMusicRxId && track.id === dedicatedMusicRxId);
    const isScreenAudio =
      Boolean(meta?.hasScreenAudio) &&
      ((meta?.screenAudioMid && mid && mid === meta.screenAudioMid) ||
        (meta?.screenAudioTrackId && track.id === meta.screenAudioTrackId) ||
        (meta?.screenStreamId && streamId && streamId === meta.screenStreamId));
    const isMic =
      (meta?.micMid && mid && mid === meta.micMid) ||
      (meta?.micTrackId && track.id === meta.micTrackId);

    if ((isMusicByMeta || isMusicByDedicated) && !isScreenAudio && !musicAudioTrack) {
      musicAudioTrack = track;
    } else if (isScreenAudio && !screenAudioTrack) {
      screenAudioTrack = track;
    } else if (isMic && !micTrack) {
      micTrack = track;
    }
  }

  // Fallback assignment: keep first audio track on mic, additional tracks on music/screen
  for (const { track } of entries) {
    if (track === micTrack || track === screenAudioTrack || track === musicAudioTrack) continue;
    if (!micTrack) {
      micTrack = track;
    } else if (
      !musicAudioTrack &&
      (meta?.hasMusicAudio || ctx.listenedMusicHostId === slot.peerId)
    ) {
      musicAudioTrack = track;
    } else if (
      !screenAudioTrack &&
      (meta?.hasScreenAudio || meta?.hasScreen || slot.remoteScreenAnnounced)
    ) {
      screenAudioTrack = track;
    } else if (!musicAudioTrack) {
      musicAudioTrack = track;
    }
  }

  const peerVol = Math.max(0, Math.min(1, ctx.peerVolumePercent / 100));

  // 1. Bind peer voice microphone audio (never clobbered by screen share audio!)
  if (micTrack) {
    const alreadyBound = slot.audioStream?.getAudioTracks().some((t) => t.id === micTrack!.id);
    if (!alreadyBound) {
      const freshAudio = new MediaStream([micTrack]);
      slot.audioStream = freshAudio;
      slot.audioEl.srcObject = freshAudio;
      slot.audioEl.muted = ctx.deafened;
      slot.audioEl.volume = peerVol;
      applySinkId(slot.audioEl, ctx.audioOutputId);
      void slot.audioEl.play().catch(() => {});

      const audioCtx = ctx.ensureAudioContext();
      if (audioCtx) {
        if (audioCtx.state === 'suspended') {
          void audioCtx.resume().catch(() => {});
        }
        try {
          if (slot.analyserSource) {
            slot.analyserSource.disconnect();
          }
          const src = audioCtx.createMediaStreamSource(freshAudio);
          const analyser = audioCtx.createAnalyser();
          analyser.fftSize = 256;
          src.connect(analyser);
          slot.analyserSource = src;
          slot.analyser = analyser;
        } catch {
          // Audio playback still works via `<audio>` even if AnalyserNode fails.
        }
      }
    }
  }

  // 2. Bind dedicated screen-share audio (plays ONLY while watching stream & not deafened)
  if (screenAudioTrack && ctx.isWatchingScreen) {
    const alreadyBound = slot.screenAudioStream
      ?.getAudioTracks()
      .some((t) => t.id === screenAudioTrack!.id);
    if (!alreadyBound) {
      const freshScreenAudio = new MediaStream([screenAudioTrack]);
      slot.screenAudioStream = freshScreenAudio;
      slot.screenAudioEl.srcObject = freshScreenAudio;
    }
    slot.screenAudioEl.muted = ctx.deafened;
    slot.screenAudioEl.volume = peerVol;
    applySinkId(slot.screenAudioEl, ctx.audioOutputId);
    void slot.screenAudioEl.play().catch(() => {});
  } else {
    slot.screenAudioStream = null;
    slot.screenAudioEl.muted = true;
    if (slot.screenAudioEl.srcObject) {
      slot.screenAudioEl.srcObject = null;
    }
  }

  // 3. Bind dedicated stereo music audio track (always pre-bound so clicking "Listen" unmutes
  //    synchronously inside the user gesture with zero autoplay failure!)
  const isListeningMusic = ctx.listenedMusicHostId === slot.peerId;
  if (musicAudioTrack) {
    if (slot.musicTransceiver?.receiver) {
      applyMusicReceiverJitterBuffer(slot.musicTransceiver.receiver);
    } else {
      const rxTr = slot.pc
        .getTransceivers()
        .find((tr) => tr.receiver.track?.id === musicAudioTrack!.id);
      applyMusicReceiverJitterBuffer(rxTr?.receiver);
    }
    const alreadyBound = slot.musicAudioStream
      ?.getAudioTracks()
      .some((t) => t.id === musicAudioTrack!.id);
    if (!alreadyBound) {
      const freshMusic = new MediaStream([musicAudioTrack]);
      slot.musicAudioStream = freshMusic;
      slot.musicAudioEl.srcObject = freshMusic;
      applySinkId(slot.musicAudioEl, ctx.audioOutputId);

      const retryPlay = () => {
        const live = getLiveState();
        if (
          live.listenedMusicHostId === slot.peerId &&
          !live.deafened &&
          !live.musicMuted
        ) {
          slot.musicAudioEl.muted = false;
          slot.musicAudioEl.volume = Math.max(0, Math.min(1, live.musicVolume / 100));
          void slot.musicAudioEl
            .play()
            .then(() => {
              teardownMusicWebAudioFallback(slot);
            })
            .catch(() => {
              startMusicWebAudioFallback(slot, freshMusic, ctx.ensureAudioContext(), {
                shouldHear: true,
                musicVolume: live.musicVolume,
              });
            });
        }
      };
      if (slot.musicUnmuteBoundTrackId !== musicAudioTrack.id) {
        slot.musicUnmuteBoundTrackId = musicAudioTrack.id;
        musicAudioTrack.addEventListener('unmute', retryPlay);
      }
    }

    if (isListeningMusic) {
      const shouldHear = !ctx.deafened && !ctx.musicMuted;
      const targetVol = Math.max(0, Math.min(1, ctx.musicVolume / 100));
      slot.musicAudioEl.volume = targetVol;
      applySinkId(slot.musicAudioEl, ctx.audioOutputId);

      if (shouldHear) {
        if (slot.musicFallbackGain) {
          slot.musicFallbackGain.gain.value = targetVol;
        } else {
          slot.musicAudioEl.muted = false;
          const curStream = slot.musicAudioStream!;
          void slot.musicAudioEl
            .play()
            .then(() => {
              teardownMusicWebAudioFallback(slot);
            })
            .catch(() => {
              startMusicWebAudioFallback(slot, curStream, ctx.ensureAudioContext(), {
                shouldHear: true,
                musicVolume: ctx.musicVolume,
              });
            });
        }
      } else {
        slot.musicAudioEl.muted = true;
        if (slot.musicFallbackGain) slot.musicFallbackGain.gain.value = 0;
      }

      attachRemoteMusicAnalyser(slot, musicAudioTrack, ctx.ensureAudioContext());
    } else {
      // Keep `srcObject` attached & muted so next "Listen" click unmutes in 0ms!
      slot.musicAudioEl.muted = true;
      teardownMusicWebAudioFallback(slot);
      teardownMusicAnalyser(slot);
    }
  } else {
    slot.musicAudioStream = null;
    slot.musicAudioEl.muted = true;
    if (slot.musicAudioEl.srcObject) {
      slot.musicAudioEl.srcObject = null;
    }
    teardownMusicWebAudioFallback(slot);
    teardownMusicAnalyser(slot);
  }
}
