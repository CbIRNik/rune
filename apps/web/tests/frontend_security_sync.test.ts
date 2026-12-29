import test from 'node:test';
import assert from 'node:assert/strict';

import {
  isSafeAttachmentDataUrl,
  isSafeImageDataUrl,
  safeDataUrlToDownloadBlob,
  sanitizeAttachment,
  sanitizeFilename,
} from '../src/utils/safeDownload';
import { decodeRichMessage, encodeRichMessage } from '../src/utils/richMessage';
import { buildSignalDedupKey, SignalDedupCache } from '../src/media/signalDedup';
import { SFrameContext } from '../src/media/sframeTransform';
import { buildRtcConfiguration, enhanceSdpForStereoMusic } from '../src/media/voiceRtcSdp';
import {
  resolveForwardWireEndpoints,
  resolveSafeBlobMimeType,
} from '../src/state/appHelpers';
import {
  buildAllowedPeersForRoom,
  generateRandomDmCallRoomId,
  isAuthorizedCallSender,
  shouldAcceptCallLifecycleSignal,
} from '../src/hooks/useCallAuth';
import {
  mergeHydratedDmChats,
  scrubSecretMessagesFromMemory,
  scrubSuperSecretMessagesForPeer,
  stringArraysEqual,
} from '../src/hooks/useDaemonSync';
import {
  DEFAULT_MEDIA_DEVICE_SETTINGS,
  type ChatMessage,
  type DirectChat,
  type GroupChat,
} from '../src/types/rune';
import { hydrateMessages, hydrateWorkspaceSnapshot } from '../src/api/hydrator';
import type { HydratedMessageWire, WorkspaceSnapshotWire } from '../src/api/daemonClient';

test('XSS attachment defense blocks javascript:, SVG, HTML and preserves safe binary blobs', async () => {
  assert.equal(isSafeAttachmentDataUrl('javascript:alert(document.domain)'), false);
  assert.equal(isSafeAttachmentDataUrl('vbscript:msgbox(1)'), false);
  assert.equal(isSafeAttachmentDataUrl('data:text/html;base64,PHNjcmlwdD5hbGVydCgxKTwvc2NyaXB0Pg=='), false);
  assert.equal(isSafeAttachmentDataUrl('data:image/svg+xml;base64,PHN2ZyBvbmxvYWQ9YWxlcnQoMSk+PC9zdmc+'), false);
  assert.equal(isSafeAttachmentDataUrl('data:application/xhtml+xml;base64,PGh0bWwvPg=='), false);
  assert.equal(isSafeAttachmentDataUrl('https://evil.example/payload.html'), false);
  assert.equal(isSafeImageDataUrl('data:image/svg+xml;base64,PHN2Zz48L3N2Zz4='), false);

  const safePng = 'data:image/png;base64,iVBORw0KGgo=';
  assert.equal(isSafeAttachmentDataUrl(safePng), true);
  assert.equal(isSafeImageDataUrl(safePng), true);

  const blob = safeDataUrlToDownloadBlob(safePng);
  assert.ok(blob !== null);
  assert.equal(blob.type, 'application/octet-stream');

  // decodeRichMessage must strip malicious dataUrl at parse time!
  const maliciousWire = encodeRichMessage({
    text: 'open invoice',
    attachment: {
      id: 'att-1',
      filename: '../../evil<script>.html',
      sizeBytes: 123,
      sizeLabel: '123 B',
      mimeType: 'text/html',
      deliveryMode: 'node',
      dataUrl: 'javascript:alert(window.__RUNE_DESKTOP_IPC__.token)',
    },
  });
  const decoded = decodeRichMessage(maliciousWire);
  assert.ok(decoded.attachment);
  assert.equal(decoded.attachment.dataUrl, undefined);
  assert.equal(decoded.attachment.mimeType, 'application/octet-stream');
  assert.ok(!decoded.attachment.filename.includes('..'));
  assert.ok(!decoded.attachment.filename.includes('/'));

  // sanitizeAttachment preserves safe dataUrl and sanitizes filenames
  const clean = sanitizeAttachment({
    id: 'att-2',
    filename: 'report.pdf',
    sizeBytes: 10,
    sizeLabel: '10 B',
    mimeType: 'application/pdf',
    deliveryMode: 'node',
    dataUrl: 'data:application/pdf;base64,JVBERi0xLjQ=',
  });
  assert.equal(clean.dataUrl, 'data:application/pdf;base64,JVBERi0xLjQ=');
  assert.equal(sanitizeFilename('..\\..\\secret.txt'), 'secret.txt');
});

test('SignalDedupCache deduplicates across epochs/seqs and expires by TTL', () => {
  const dedup = new SignalDedupCache(4, 1000);
  const k1 = buildSignalDedupKey('alice', 'room1', 'call_end', 1, 7, '{}');
  const k2 = buildSignalDedupKey('alice', 'room1', 'call_end', 2, 7, '{}');

  assert.equal(dedup.remember(k1, 100), true);
  assert.equal(dedup.remember(k1, 500), false, 'duplicate within TTL must be rejected');
  assert.equal(dedup.remember(k2, 500), true, 'new remote session epoch must be accepted');
  assert.equal(dedup.remember(k1, 1200), true, 'expired key may be re-accepted after TTL');

  // Bounded eviction check
  for (let i = 0; i < 10; i += 1) {
    dedup.remember(`k-${i}`, 2000 + i);
  }
  assert.ok(dedup.size() <= 4);
});

test('SFrameContext AES-256-GCM roundtrip, tamper rejection, and truthful isActive()', async () => {
  const ctx = new SFrameContext();
  assert.equal(ctx.isActive(), false);

  const rawKey = new Uint8Array(32);
  for (let i = 0; i < 32; i += 1) rawKey[i] = i + 1;
  const keyB64 = Buffer.from(rawKey).toString('base64');

  const ok = await ctx.setKeyBase64(keyB64);
  assert.equal(ok, true);
  assert.equal(ctx.hasKey(), true);
  // Still false because no RTCRtpSender/RTCRtpReceiver transform is attached (honest UI badge!).
  assert.equal(ctx.isActive(), false);

  const plain = new TextEncoder().encode('hello sframe media frame payload');
  const encrypted = await ctx.encryptFrameBytes(plain);
  assert.ok(encrypted !== null);
  assert.ok(encrypted.byteLength > plain.byteLength + 16);

  const decrypted = await ctx.decryptFrameBytes(encrypted);
  assert.ok(decrypted !== null);
  assert.equal(new TextDecoder().decode(decrypted), 'hello sframe media frame payload');

  // Tamper ciphertext byte -> MUST fail authentication!
  const tamperedCt = new Uint8Array(encrypted);
  tamperedCt[tamperedCt.length - 1] ^= 0xff;
  assert.equal(await ctx.decryptFrameBytes(tamperedCt), null);

  // Tamper SFrame header byte (AAD bound!) -> MUST fail authentication!
  const tamperedHdr = new Uint8Array(encrypted);
  tamperedHdr[2] ^= 0x01;
  assert.equal(await ctx.decryptFrameBytes(tamperedHdr), null);

  // Two distinct peers sharing the EXACT SAME MLS key MUST generate unique AES-256-GCM IVs
  // (preventing catastrophic multi-peer AES-GCM nonce reuse!) and cross-decrypt cleanly!
  const peerB = new SFrameContext();
  assert.equal(await peerB.setKeyBase64(keyB64), true);
  const encA = await ctx.encryptFrameBytes(plain);
  const encB = await peerB.encryptFrameBytes(plain);
  assert.ok(encA !== null && encB !== null);
  const ivSaltA = Buffer.from(encA.subarray(3, 8)).toString('hex');
  const ivSaltB = Buffer.from(encB.subarray(3, 8)).toString('hex');
  assert.notEqual(ivSaltA, ivSaltB, 'distinct peers with shared MLS key MUST NOT reuse AES-GCM IVs!');
  const decByB = await peerB.decryptFrameBytes(encA);
  const decByA = await ctx.decryptFrameBytes(encB);
  assert.equal(new TextDecoder().decode(decByB!), 'hello sframe media frame payload');
  assert.equal(new TextDecoder().decode(decByA!), 'hello sframe media frame payload');
});

test('SFrameContext attachToReceiver blocks cleartext downgrade once a valid SFrame frame is seen', async () => {
  const senderCtx = new SFrameContext();
  const receiverCtx = new SFrameContext();
  const rawKey = new Uint8Array(32);
  for (let i = 0; i < 32; i += 1) rawKey[i] = 0xa0 + i;
  const keyB64 = Buffer.from(rawKey).toString('base64');
  assert.equal(await senderCtx.setKeyBase64(keyB64), true);
  assert.equal(await receiverCtx.setKeyBase64(keyB64), true);

  const encFrame1 = await senderCtx.encryptFrameBytes(new TextEncoder().encode('sframe-1'));
  const encFrame2 = await senderCtx.encryptFrameBytes(new TextEncoder().encode('sframe-2'));
  assert.ok(encFrame1 && encFrame2);

  // Tampered SFrame frame (valid magic/version, corrupted tag)
  const tamperedSFrame = new Uint8Array(encFrame1);
  tamperedSFrame[tamperedSFrame.length - 1] ^= 0xff;

  const toBuf = (u8: Uint8Array): ArrayBuffer =>
    u8.buffer.slice(u8.byteOffset, u8.byteOffset + u8.byteLength);

  const inputFrames: Array<{ data: ArrayBuffer }> = [
    // 1. Pre-SFrame transitional cleartext frame -> allowed before first authenticated SFrame.
    { data: toBuf(new TextEncoder().encode('pre-transition-clear')) },
    // 2. Tampered SFrame frame -> dropped (must NOT latch or emit).
    { data: toBuf(tamperedSFrame) },
    // 3. Valid SFrame frame -> decrypted & emitted; latches downgrade protection!
    { data: toBuf(encFrame1) },
    // 4. Subsequent unencrypted cleartext frame (downgrade attack!) -> MUST BE DROPPED!
    { data: toBuf(new TextEncoder().encode('injected-cleartext-downgrade')) },
    // 5. Short unencrypted frame -> MUST BE DROPPED!
    { data: toBuf(new Uint8Array([1, 2, 3])) },
    // 6. Another tampered SFrame frame -> MUST BE DROPPED!
    { data: toBuf(tamperedSFrame) },
    // 7. Subsequent valid SFrame frame -> decrypted & emitted cleanly!
    { data: toBuf(encFrame2) },
  ];

  const outputTexts: string[] = [];
  let doneResolve!: () => void;
  const donePromise = new Promise<void>((resolve) => {
    doneResolve = resolve;
  });

  const readable = new ReadableStream<{ data: ArrayBuffer }>({
    start(controller) {
      for (const f of inputFrames) {
        controller.enqueue(f);
      }
      controller.close();
    },
  });
  const writable = new WritableStream<{ data: ArrayBuffer }>({
    write(chunk) {
      outputTexts.push(new TextDecoder().decode(new Uint8Array(chunk.data)));
    },
    close() {
      doneResolve();
    },
  });

  const mockReceiver = {
    createEncodedStreams: () => ({ readable, writable }),
  } as unknown as RTCRtpReceiver;

  assert.equal(receiverCtx.attachToReceiver(mockReceiver), true);
  assert.equal(receiverCtx.isActive(), true);
  await donePromise;

  assert.deepEqual(outputTexts, ['pre-transition-clear', 'sframe-1', 'sframe-2']);
});

test('Call authorization rejects strangers, blocked users, and spoofed remote call_end', () => {
  const r1 = generateRandomDmCallRoomId();
  const r2 = generateRandomDmCallRoomId();
  assert.match(r1, /^voice:dm:call-[0-9a-f]{32}$/);
  assert.notEqual(r1, r2);

  const contacts = [
    { id: 'bob', runeId: 'bob', displayName: 'Bob', status: 'online' as const, devices: [] },
  ];
  assert.equal(isAuthorizedCallSender('bob', contacts, [], [], []), true);
  assert.equal(isAuthorizedCallSender('bob', contacts, [], [], ['bob']), false, 'blocked friend must be rejected');
  assert.equal(isAuthorizedCallSender('eve', contacts, [], [], []), false, 'stranger must be rejected');

  const allowed = buildAllowedPeersForRoom(r1, ['bob'], [], [], 'alice');
  assert.equal(allowed.has('bob'), true);
  assert.equal(allowed.has('eve'), false);

  // Valid call_end from active peer with matching callId
  assert.equal(
    shouldAcceptCallLifecycleSignal({
      senderId: 'bob',
      signalRoomId: r1,
      signalCallId: 'call-123',
      activeWireRoomId: r1,
      activeCallId: 'call-123',
      expectedPeerIds: ['bob'],
    }),
    true,
  );
  // Spoofed call_end from attacker Eve -> rejected!
  assert.equal(
    shouldAcceptCallLifecycleSignal({
      senderId: 'eve',
      signalRoomId: r1,
      signalCallId: 'call-123',
      activeWireRoomId: r1,
      activeCallId: 'call-123',
      expectedPeerIds: ['bob'],
    }),
    false,
  );
  // Stale call_end with mismatched callId -> rejected!
  assert.equal(
    shouldAcceptCallLifecycleSignal({
      senderId: 'bob',
      signalRoomId: r1,
      signalCallId: 'call-old',
      activeWireRoomId: r1,
      activeCallId: 'call-123',
      expectedPeerIds: ['bob'],
    }),
    false,
  );
  // Empty expectedPeerIds MUST fail closed (never accept arbitrary stranger)!
  assert.equal(
    shouldAcceptCallLifecycleSignal({
      senderId: 'eve',
      signalRoomId: r1,
      signalCallId: 'call-123',
      activeWireRoomId: r1,
      activeCallId: 'call-123',
      expectedPeerIds: [],
    }),
    false,
  );
});

test('Sync helpers preserve unread counts and scrub Secret & SuperSecret messages from RAM', () => {
  assert.equal(stringArraysEqual(['me', 'bob'], ['me', 'bob']), true);
  assert.equal(stringArraysEqual(['me', 'bob'], ['me']), false);

  const prevChat: DirectChat = {
    id: 'dm-1',
    peerId: 'bob',
    peerRuneId: 'bob',
    peerName: 'Bob',
    peerStatus: 'online',
    chatType: 'common',
    unreadCount: 5,
    lastMessagePreview: 'Latest msg',
    lastActivity: '12:00',
  };
  const hydratedChat: DirectChat = {
    ...prevChat,
    unreadCount: 0,
    lastMessagePreview: 'Common',
    lastActivity: '',
  };
  const merged = mergeHydratedDmChats(
    [prevChat],
    [hydratedChat],
    new Set(['bob']),
    new Map(),
    new Map(),
    new Set(),
  );
  assert.equal(merged[0].unreadCount, 5);
  assert.equal(merged[0].lastMessagePreview, 'Latest msg');

  const mkMsg = (id: string, scopeId: string, privacyLevel: ChatMessage['privacyLevel']): ChatMessage => ({
    id,
    scopeId,
    senderId: 'bob',
    senderName: 'Bob',
    body: 'secret text',
    createdAt: '12:00',
    privacyLevel,
  });

  const mem: Record<string, ChatMessage[]> = {
    'dm-common-bob': [
      mkMsg('m1', 'dm-common-bob', 'common'),
      mkMsg('m2', 'dm-common-bob', 'secret'),
      mkMsg('m3', 'dm-common-bob', 'super_secret'),
    ],
    'dm-ss-bob': [mkMsg('m4', 'dm-ss-bob', 'super_secret')],
    'dm-charlie': [mkMsg('m5', 'dm-charlie', 'super_secret')],
  };

  const afterSecretLock = scrubSecretMessagesFromMemory(mem);
  assert.equal(afterSecretLock['dm-common-bob'].some((m) => m.privacyLevel === 'secret'), false);
  assert.equal(afterSecretLock['dm-common-bob'].some((m) => m.id === 'm1'), true);

  const afterBurnBob = scrubSuperSecretMessagesForPeer(
    afterSecretLock,
    'bob',
    ['dm-ss-bob'],
    ['dm-common-bob'],
  );
  assert.equal(afterBurnBob['dm-ss-bob'], undefined, 'dedicated SuperSecret chat must be deleted');
  assert.equal(
    afterBurnBob['dm-common-bob'].some((m) => m.privacyLevel === 'super_secret'),
    false,
    'per-message SuperSecret inside Common DM must also be burned',
  );
  assert.equal(
    afterBurnBob['dm-charlie'].length,
    1,
    'other peers SuperSecret messages must remain untouched',
  );
});

test('VoiceRtc SDP/ICE helpers enforce forceTurnRelay fail-closed and stereo Opus fmtp', () => {
  const relayNoTurn = buildRtcConfiguration({
    mediaSettings: { ...DEFAULT_MEDIA_DEVICE_SETTINGS, forceTurnRelay: true },
    nodeIceServers: [{ urls: 'stun:node.example:3478' }],
    hasSframeKey: false,
  });
  assert.equal(relayNoTurn.config.iceTransportPolicy, 'relay');
  assert.deepEqual(relayNoTurn.config.iceServers, []);
  assert.ok(relayNoTurn.turnWarning !== null, 'relay mode with no TURN must emit warning');

  const relayWithTurn = buildRtcConfiguration({
    mediaSettings: { ...DEFAULT_MEDIA_DEVICE_SETTINGS, forceTurnRelay: true },
    nodeIceServers: [
      { urls: 'stun:node.example:3478' },
      { urls: 'turns:turn.example:5349', username: 'u', credential: 'p' },
    ],
    hasSframeKey: false,
  });
  assert.equal(relayWithTurn.config.iceTransportPolicy, 'relay');
  assert.equal(relayWithTurn.config.iceServers?.length, 1);
  assert.equal(relayWithTurn.turnWarning, null);

  const sampleSdp = [
    'v=0',
    'm=audio 9 UDP/TLS/RTP/SAVPF 111',
    'a=rtpmap:111 opus/48000/2',
    'a=fmtp:111 minptime=10;useinbandfec=1',
  ].join('\r\n');
  const enhanced = enhanceSdpForStereoMusic(sampleSdp, true)!;
  assert.ok(enhanced.includes('stereo=1'));
  assert.ok(enhanced.includes('sprop-stereo=1'));
  assert.ok(enhanced.includes('maxaveragebitrate=128000'));
});

test('resolveSafeBlobMimeType clamps dangerous MIME types and resolveForwardWireEndpoints validates IDs', () => {
  assert.equal(
    resolveSafeBlobMimeType(new Uint8Array([0x3c, 0x68, 0x74, 0x6d, 0x6c, 0x3e]), 'text/html'),
    'application/octet-stream',
  );
  assert.equal(
    resolveSafeBlobMimeType(new Uint8Array([0x3c, 0x73, 0x76, 0x67, 0x3e]), 'image/svg+xml'),
    'application/octet-stream',
  );
  // RIFF....WAVE magic bytes -> audio/wav
  const wavHeader = new Uint8Array([
    0x52, 0x49, 0x46, 0x46, 0, 0, 0, 0, 0x57, 0x41, 0x56, 0x45,
  ]);
  assert.equal(resolveSafeBlobMimeType(wavHeader, 'audio/webm'), 'audio/wav');

  const peerHex = 'a'.repeat(64);
  const groupHex = 'b'.repeat(64);
  const dmUuid = '11111111-1111-4111-8111-111111111111';
  const msgUuid = '22222222-2222-4222-8222-222222222222';
  const dmChats: DirectChat[] = [
    {
      id: dmUuid,
      peerId: peerHex,
      peerRuneId: peerHex,
      peerName: 'Bob',
      peerStatus: 'online',
      chatType: 'common',
      unreadCount: 0,
      lastMessagePreview: '',
      lastActivity: '',
    },
  ];
  const groups: GroupChat[] = [
    {
      id: groupHex,
      name: 'Core',
      chatType: 'common',
      ownerId: 'me',
      members: [],
      unreadCount: 0,
      lastMessagePreview: '',
      lastActivity: '',
    },
  ];
  // Valid DM -> Group forward resolves to daemon wire coordinates
  const okFwd = resolveForwardWireEndpoints({
    sourceUiScopeId: dmUuid,
    sourceMsgId: msgUuid,
    targetUiScopeId: groupHex,
    dmChats,
    groups,
    guilds: [],
  });
  assert.ok(okFwd !== null);
  assert.equal(okFwd.sourceScopeId, `dm:${peerHex}:${dmUuid}`);
  assert.equal(okFwd.targetGroupId, groupHex);

  // Synthetic non-UUID message ID MUST fail closed (`null`) so UI cannot bypass daemon policy!
  const blockedFwd = resolveForwardWireEndpoints({
    sourceUiScopeId: dmUuid,
    sourceMsgId: 'local-ephemeral-123',
    targetUiScopeId: groupHex,
    dmChats,
    groups,
    guilds: [],
  });
  assert.equal(blockedFwd, null);
});

test('SFrameContext attachToSender fails closed when key clears mid-call & receiver handles key rotation + 0-byte DTX', async () => {
  const senderCtx = new SFrameContext();
  const receiverCtx = new SFrameContext();
  const key1 = new Uint8Array(32).fill(0x11);
  const key2 = new Uint8Array(32).fill(0x22);
  assert.equal(await senderCtx.setKeyBase64(Buffer.from(key1).toString('base64')), true);
  assert.equal(await receiverCtx.setKeyBase64(Buffer.from(key1).toString('base64')), true);

  const toBuf = (u8: Uint8Array): ArrayBuffer =>
    u8.buffer.slice(u8.byteOffset, u8.byteOffset + u8.byteLength);

  // 1. Verify attachToSender encrypts active frames, passes 0-byte DTX, and DROPS non-empty frames
  //    (NEVER leaks plaintext!) if the key is cleared mid-call.
  let senderCtrl!: ReadableStreamDefaultController<{ data: ArrayBuffer }>;
  const senderReadable = new ReadableStream<{ data: ArrayBuffer }>({
    start(c) {
      senderCtrl = c;
    },
  });
  const sentFrames: Uint8Array[] = [];
  let senderDone!: () => void;
  const senderDonePromise = new Promise<void>((r) => {
    senderDone = r;
  });
  const senderWritable = new WritableStream<{ data: ArrayBuffer }>({
    write(chunk) {
      sentFrames.push(new Uint8Array(chunk.data));
    },
    close() {
      senderDone();
    },
  });
  const mockSender = {
    createEncodedStreams: () => ({ readable: senderReadable, writable: senderWritable }),
  } as unknown as RTCRtpSender;
  assert.equal(senderCtx.attachToSender(mockSender), true);

  senderCtrl.enqueue({ data: toBuf(new TextEncoder().encode('secret-voice-1')) });
  await new Promise((r) => setTimeout(r, 20));
  assert.equal(sentFrames.length, 1);
  assert.equal(sentFrames[0][0], 0x52, 'encrypted frame must start with SFrame magic 0x52');

  // Clear key mid-call -> subsequent non-empty frame MUST be dropped (not emitted as plaintext!),
  // while 0-byte DTX frame still passes through.
  await senderCtx.setKeyBase64(null);
  senderCtrl.enqueue({ data: toBuf(new TextEncoder().encode('must-not-leak-plaintext')) });
  senderCtrl.enqueue({ data: new ArrayBuffer(0) });
  senderCtrl.close();
  await senderDonePromise;

  assert.equal(sentFrames.length, 2, 'non-empty frame without key MUST be dropped');
  assert.equal(sentFrames[1].byteLength, 0, '0-byte DTX frame should pass through');
  for (const frame of sentFrames) {
    assert.equal(
      new TextDecoder().decode(frame).includes('must-not-leak-plaintext'),
      false,
      'attachToSender MUST NEVER leak plaintext media!',
    );
  }

  // 2. Verify attachToReceiver handles mid-call key rotation & 0-byte DTX while staying latched
  //    against cleartext downgrade!
  assert.equal(await senderCtx.setKeyBase64(Buffer.from(key1).toString('base64')), true);
  const encKey1 = (await senderCtx.encryptFrameBytes(new TextEncoder().encode('epoch-1')))!;
  assert.equal(await senderCtx.setKeyBase64(Buffer.from(key2).toString('base64')), true);
  const encKey2 = (await senderCtx.encryptFrameBytes(new TextEncoder().encode('epoch-2')))!;

  let rxCtrl!: ReadableStreamDefaultController<{ data: ArrayBuffer }>;
  const rxReadable = new ReadableStream<{ data: ArrayBuffer }>({
    start(c) {
      rxCtrl = c;
    },
  });
  const rxOutputs: Uint8Array[] = [];
  let rxDone!: () => void;
  const rxDonePromise = new Promise<void>((r) => {
    rxDone = r;
  });
  const rxWritable = new WritableStream<{ data: ArrayBuffer }>({
    write(chunk) {
      rxOutputs.push(new Uint8Array(chunk.data));
    },
    close() {
      rxDone();
    },
  });
  const mockReceiver = {
    createEncodedStreams: () => ({ readable: rxReadable, writable: rxWritable }),
  } as unknown as RTCRtpReceiver;
  assert.equal(receiverCtx.attachToReceiver(mockReceiver), true);

  // Valid epoch-1 frame latches SFrame downgrade protection
  rxCtrl.enqueue({ data: toBuf(encKey1) });
  // 0-byte Opus DTX frame passes through even after latch
  rxCtrl.enqueue({ data: new ArrayBuffer(0) });
  await new Promise((r) => setTimeout(r, 20));

  // Rotate receiver to key2 mid-call
  assert.equal(await receiverCtx.setKeyBase64(Buffer.from(key2).toString('base64')), true);
  // Stale epoch-1 frame -> dropped; cleartext downgrade -> dropped; epoch-2 frame -> decrypted!
  rxCtrl.enqueue({ data: toBuf(encKey1) });
  rxCtrl.enqueue({ data: toBuf(new TextEncoder().encode('downgrade-after-rotation')) });
  rxCtrl.enqueue({ data: toBuf(encKey2) });
  rxCtrl.close();
  await rxDonePromise;

  assert.equal(rxOutputs.length, 3);
  assert.equal(new TextDecoder().decode(rxOutputs[0]), 'epoch-1');
  assert.equal(rxOutputs[1].byteLength, 0);
  assert.equal(new TextDecoder().decode(rxOutputs[2]), 'epoch-2');
});

test('hydrateWorkspaceSnapshot collapses DMs to 1 chat per friend and hydrateMessages maps group read_by', () => {
  const selfHex = '1'.repeat(64);
  const bobHex = '2'.repeat(64);
  const charlieHex = '3'.repeat(64);
  const daveHex = '4'.repeat(64);
  const snap = {
    profile_id: 'prof-1',
    rune_id: selfHex,
    display_name: 'Alice',
    bio: '',
    contact_rune_link: 'rune://contact/test',
    p2p_addr_json: null,
    client_prefs_json: null,
    device_cert: {
      rune_id: selfHex,
      device_pubkey: 'dev-pub-1',
      label: 'Mac',
      issued_at: 1_700_000_000,
      signature: '',
    },
    secret_layer_configured: false,
    secret_layer_unlocked: false,
    wipe_policy: { enabled: false, max_attempts: 5, target: 'Everything' },
    user_profiles: [],
    social_graph: {
      version: 1,
      updated_at: 1_700_000_000,
      display_name: 'Alice',
      bio: '',
      friends: {
        [bobHex]: { rune_id: bobHex, display_name: 'Bob', added_at: 100, sort_order: 0, pinned: false },
        [charlieHex]: { rune_id: charlieHex, display_name: 'Charlie', added_at: 101, sort_order: 1, pinned: false },
        [daveHex]: { rune_id: daveHex, display_name: 'Dave', added_at: 102, sort_order: 2, pinned: false },
      },
      blocked_users: [],
      dm_chats: {
        // Bob has legacy shadow + common + secret -> must collapse strictly to the 1 common chat
        'dm-bob-shadow': {
          chat_id: 'dm-bob-shadow',
          peer: bobHex,
          chat_level: 'Shadow',
          title: 'Shadow',
          pinned: false,
          sort_order: 0,
          created_at: 100,
        },
        'dm-bob-common': {
          chat_id: 'dm-bob-common',
          peer: bobHex,
          chat_level: 'Common',
          title: 'Main',
          pinned: false,
          sort_order: 1,
          created_at: 101,
        },
        'dm-bob-secret': {
          chat_id: 'dm-bob-secret',
          peer: bobHex,
          chat_level: 'Secret',
          title: 'Secret',
          pinned: false,
          sort_order: 2,
          created_at: 102,
        },
        // Charlie only has a legacy Shadow DM -> preserved with wire chatType 'shadow' so daemon allows sends
        'dm-charlie-shadow': {
          chat_id: 'dm-charlie-shadow',
          peer: charlieHex,
          chat_level: 'Shadow',
          title: 'Old Shadow',
          pinned: false,
          sort_order: 0,
          created_at: 103,
        },
        // Dave only has a locked Secret DM -> excluded while privacy modes are disabled
        'dm-dave-secret': {
          chat_id: 'dm-dave-secret',
          peer: daveHex,
          chat_level: 'Secret',
          title: 'Locked Secret',
          pinned: false,
          sort_order: 0,
          created_at: 104,
        },
      },
      groups: {},
      known_nodes: [],
      vault_config: { mode: 'Disabled', manual_nodes: [], auto_replica_count: 1 },
      privacy_settings: {
        auto_lock_secs: null,
        secret_auto_lock_secs: null,
        send_read_receipts: true,
        auto_link_previews: true,
        peer_volumes: {},
      },
    },
    guilds: [],
    group_configs: [],
  } as unknown as WorkspaceSnapshotWire;

  const hydrated = hydrateWorkspaceSnapshot(snap, 'ru');
  assert.equal(hydrated.dmChats.length, 2, 'must keep strictly 1 chat per non-secret friend');
  const bobChat = hydrated.dmChats.find((c) => c.peerId === bobHex);
  const charlieChat = hydrated.dmChats.find((c) => c.peerId === charlieHex);
  const daveChat = hydrated.dmChats.find((c) => c.peerId === daveHex);
  assert.equal(bobChat?.id, 'dm-bob-common');
  assert.equal(bobChat?.chatType, 'common');
  assert.equal(charlieChat?.id, 'dm-charlie-shadow');
  assert.equal(charlieChat?.chatType, 'shadow');
  assert.equal(daveChat, undefined);

  const wireMsgs: HydratedMessageWire[] = [
    {
      msg_id: 'msg-1',
      sender: selfHex,
      body: 'Hello group',
      created_at: 1_700_000_010,
      edited_at: null,
      is_deleted: false,
      privacy_level: 'Common',
      receipt_status: 'Read',
      read_by: [
        { by: selfHex, status: 'Read', at: 1_700_000_011 },
        { by: bobHex, status: 'Read', at: 1_700_000_012 },
        { by: charlieHex, status: 'Delivered', at: 1_700_000_013 },
        { by: daveHex, status: 'Read', at: 1_700_000_015 },
      ],
    },
  ];
  const msgs = hydrateMessages(wireMsgs, 'grp-1', selfHex, 'Alice', hydrated.contacts, []);
  assert.equal(msgs.length, 1);
  assert.deepEqual(msgs[0].readBy, [
    { userId: bobHex, readAt: 1_700_000_012 },
    { userId: daveHex, readAt: 1_700_000_015 },
  ]);
});
