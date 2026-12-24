import { PrivacyLevel, WipePolicyConfig } from '../types/rune';

/**
 * Typed IPC client for local `rune-daemon` (`crates/rune-daemon/src/ipc.rs`).
 *
 * Security invariants:
 * - Bearer token is kept strictly in `sessionStorage` (cleared on tab close) or memory,
 *   NEVER persisted in `localStorage` and NEVER sent in URL query strings.
 * - HTTP calls use `Authorization: Bearer <token>`.
 * - WebSocket calls use `Sec-WebSocket-Protocol: ['rune-ipc.v1', 'rune-bearer.<token>']`
 *   followed by mandatory `Handshake { ipc_version: 1 }`.
 */

export const IPC_PROTOCOL_VERSION = 1;
export const DEFAULT_DAEMON_URL = 'http://127.0.0.1:17890';

const SESSION_STORAGE_KEY = 'rune.ipc.session.v1';

export type WirePrivacyLevel = 'Common' | 'Shadow' | 'Secret' | 'SuperSecret';
export type WireChannelKind = 'Text' | 'Voice';
export type WireJoinPolicy = 'Private' | 'Knock' | 'Public';
export type WireHistoryVisibility = 'Strict' | 'Shared';

export function toWirePrivacy(level: PrivacyLevel): WirePrivacyLevel {
  switch (level) {
    case 'common':
      return 'Common';
    case 'shadow':
      return 'Shadow';
    case 'secret':
      return 'Secret';
    case 'super_secret':
      return 'SuperSecret';
  }
}

export function fromWirePrivacy(level: WirePrivacyLevel): PrivacyLevel {
  switch (level) {
    case 'Common':
      return 'common';
    case 'Shadow':
      return 'shadow';
    case 'Secret':
      return 'secret';
    case 'SuperSecret':
      return 'super_secret';
  }
}

export function isHex64(value: string): boolean {
  return /^[0-9a-fA-F]{64}$/.test(value);
}

export interface NodeEndpointWire {
  node_id: string;
  relay_url: string | null;
  api_url: string | null;
  direct_addrs: string[];
}

export type LargeFileStrategyWire =
  | 'P2POnly'
  | 'AutoPublicNode'
  | { ManualNode: NodeEndpointWire };

export interface LocalProfileSummaryWire {
  profile_id: string;
  rune_id: string;
  display_name: string;
  biometric_enabled: boolean;
}

export type ClientCommand =
  | { type: 'handshake'; client_name: string; ipc_version: number }
  | { type: 'list_local_profiles' }
  | {
      type: 'create_account';
      display_name: string;
      local_password: string;
      hidden: boolean;
      word_count: 12 | 24;
    }
  | {
      type: 'recover_from_seed';
      mnemonic: string;
      display_name: string;
      local_password: string;
      hidden: boolean;
      vault_node: NodeEndpointWire | null;
    }
  | { type: 'unlock_profile'; profile_id: string | null; password: string }
  | { type: 'lock_profile' }
  | { type: 'change_local_password'; old_password: string; new_password: string }
  | { type: 'update_wipe_policy'; policy: WipePolicyConfig }
  | {
      type: 'delete_account';
      delete_everywhere: boolean;
      delete_guild_messages: boolean;
      confirm_password: string;
    }
  | { type: 'generate_contact_rune'; routing_hints: NodeEndpointWire[] }
  | { type: 'import_rune_link'; link: string }
  | { type: 'create_dm_chat'; peer: string; chat_level: WirePrivacyLevel }
  | { type: 'accept_dm_chat'; peer: string; chat_level: WirePrivacyLevel }
  | { type: 'propose_chat_downgrade'; peer: string; new_level: WirePrivacyLevel }
  | { type: 'accept_chat_downgrade'; peer: string; new_level: WirePrivacyLevel }
  | {
      type: 'create_guild';
      name: string;
      primary_node: NodeEndpointWire;
      join_policy: WireJoinPolicy;
      history_visibility: WireHistoryVisibility;
    }
  | { type: 'invite_member'; guild_id: string; member: string; role_id: number }
  | { type: 'create_channel'; guild_id: string; name: string; kind: WireChannelKind }
  | { type: 'ban_member'; guild_id: string; member: string }
  | { type: 'assign_role'; guild_id: string; member: string; role_id: number }
  | { type: 'sync_vault' }
  | { type: 'drain_p2p_inbox' }
  | { type: 'drain_p2p_outbox'; peer: string }
  | {
      type: 'send_guild_message';
      guild_id: string;
      channel_id: string;
      body: string;
      reply_to: string | null;
    }
  | {
      type: 'send_direct_message';
      peer: string;
      privacy_level: WirePrivacyLevel;
      body: string;
      reply_to: string | null;
      large_file_strategy: LargeFileStrategyWire | null;
    }
  | {
      type: 'edit_message';
      scope_id: string;
      channel_id: string;
      target_msg_id: string;
      new_body: string;
    }
  | {
      type: 'delete_message';
      scope_id: string;
      channel_id: string;
      target_msg_id: string;
    }
  | { type: 'configure_secret_layer'; secret_password: string }
  | { type: 'unlock_secret_layer'; secret_password: string }
  | { type: 'lock_secret_layer' }
  | { type: 'close_super_secret_session'; peer: string; burn_for_both: boolean };

export type DaemonEvent =
  | {
      type: 'handshake_ack';
      daemon_version: string;
      ipc_version: number;
      compatible: boolean;
    }
  | { type: 'local_profiles'; profiles: LocalProfileSummaryWire[] }
  | { type: 'account_created'; profile_id: string; rune_id: string; mnemonic: string }
  | { type: 'profile_unlocked'; profile_id: string; rune_id: string; display_name: string }
  | { type: 'profile_locked' }
  | { type: 'account_wiped'; reason: string }
  | { type: 'contact_rune_generated'; link: string }
  | { type: 'guild_created'; guild_id: string; default_channel_id: string }
  | { type: 'guild_joined'; guild_id: string; default_channel_id: string }
  | {
      type: 'guild_welcome_received';
      sender: string;
      guild_id: string;
      primary_node: NodeEndpointWire;
      welcome_bytes: number[];
    }
  | { type: 'dm_chat_invite_received'; peer: string; chat_level: WirePrivacyLevel }
  | {
      type: 'chat_downgrade_proposed';
      peer: string;
      from_level: WirePrivacyLevel;
      to_level: WirePrivacyLevel;
    }
  | { type: 'chat_privacy_changed'; peer: string; new_level: WirePrivacyLevel }
  | { type: 'command_ok'; command: string }
  | {
      type: 'message_received';
      scope_id: string;
      channel_id: string;
      msg_id: string;
      sender: string;
      privacy_level: WirePrivacyLevel;
      body: string;
      created_at: number;
    }
  | {
      type: 'message_edited';
      scope_id: string;
      channel_id: string;
      msg_id: string;
      new_body: string;
      edited_at: number;
    }
  | {
      type: 'message_deleted';
      scope_id: string;
      channel_id: string;
      msg_id: string;
      deleted_by: string;
    }
  | { type: 'super_secret_burned'; peer: string }
  | { type: 'error'; code: string; message: string };

export interface IpcHealthResponse {
  status: string;
  daemon_version: string;
  ipc_version: number;
  unlocked: boolean;
  p2p_addr: unknown | null;
}

export interface DaemonConnectionConfig {
  baseUrl: string;
  token: string;
}

export type DaemonConnectionStatus = 'preview' | 'connecting' | 'connected' | 'error';

export function loadSessionDaemonConfig(): DaemonConnectionConfig {
  try {
    const raw = window.sessionStorage.getItem(SESSION_STORAGE_KEY);
    if (!raw) return { baseUrl: DEFAULT_DAEMON_URL, token: '' };
    const parsed = JSON.parse(raw) as Partial<DaemonConnectionConfig>;
    return {
      baseUrl: typeof parsed.baseUrl === 'string' && parsed.baseUrl ? parsed.baseUrl : DEFAULT_DAEMON_URL,
      token: typeof parsed.token === 'string' ? parsed.token : '',
    };
  } catch {
    return { baseUrl: DEFAULT_DAEMON_URL, token: '' };
  }
}

export function saveSessionDaemonConfig(config: DaemonConnectionConfig): void {
  try {
    window.sessionStorage.setItem(SESSION_STORAGE_KEY, JSON.stringify(config));
  } catch {
    // Ignore storage quota errors in restricted browsing contexts.
  }
}

export function clearSessionDaemonConfig(): void {
  try {
    window.sessionStorage.removeItem(SESSION_STORAGE_KEY);
  } catch {
    // Ignore.
  }
}

function normalizeBaseUrl(raw: string): string {
  return raw.trim().replace(/\/+$/, '');
}

function toWsUrl(httpBaseUrl: string): string {
  const clean = normalizeBaseUrl(httpBaseUrl);
  if (clean.startsWith('https://')) {
    return `wss://${clean.slice('https://'.length)}/v1/ws`;
  }
  if (clean.startsWith('http://')) {
    return `ws://${clean.slice('http://'.length)}/v1/ws`;
  }
  return `ws://${clean}/v1/ws`;
}

export class RuneDaemonClient {
  private config: DaemonConnectionConfig;
  private ws: WebSocket | null = null;
  private eventListeners = new Set<(event: DaemonEvent) => void>();
  private statusListeners = new Set<(status: DaemonConnectionStatus, detail?: string) => void>();
  private status: DaemonConnectionStatus = 'preview';

  constructor(initialConfig?: DaemonConnectionConfig) {
    this.config = initialConfig ?? loadSessionDaemonConfig();
  }

  getConfig(): DaemonConnectionConfig {
    return { ...this.config };
  }

  getStatus(): DaemonConnectionStatus {
    return this.status;
  }

  isConnected(): boolean {
    return this.status === 'connected';
  }

  onEvent(listener: (event: DaemonEvent) => void): () => void {
    this.eventListeners.add(listener);
    return () => this.eventListeners.delete(listener);
  }

  onStatusChange(listener: (status: DaemonConnectionStatus, detail?: string) => void): () => void {
    this.statusListeners.add(listener);
    return () => this.statusListeners.delete(listener);
  }

  private setStatus(next: DaemonConnectionStatus, detail?: string): void {
    this.status = next;
    for (const fn of this.statusListeners) {
      fn(next, detail);
    }
  }

  private emitEvent(event: DaemonEvent): void {
    for (const fn of this.eventListeners) {
      fn(event);
    }
  }

  async checkHealth(configOverride?: DaemonConnectionConfig): Promise<IpcHealthResponse> {
    const cfg = configOverride ?? this.config;
    const base = normalizeBaseUrl(cfg.baseUrl);
    if (!cfg.token.trim()) {
      throw new Error('Укажите Bearer-токен локального демона');
    }
    const resp = await fetch(`${base}/v1/health`, {
      method: 'GET',
      headers: {
        Authorization: `Bearer ${cfg.token.trim()}`,
      },
    });
    if (resp.status === 401 || resp.status === 403) {
      throw new Error('Неверный Bearer-токен или запрещённый Origin');
    }
    if (!resp.ok) {
      throw new Error(`HTTP ${resp.status} от rune-daemon`);
    }
    return (await resp.json()) as IpcHealthResponse;
  }

  async connect(config: DaemonConnectionConfig): Promise<IpcHealthResponse> {
    this.disconnect(false);
    this.config = {
      baseUrl: normalizeBaseUrl(config.baseUrl) || DEFAULT_DAEMON_URL,
      token: config.token.trim(),
    };
    this.setStatus('connecting');

    try {
      const health = await this.checkHealth(this.config);
      if (health.ipc_version !== IPC_PROTOCOL_VERSION) {
        throw new Error(
          `Несовместимая версия IPC: демон v${health.ipc_version}, клиент v${IPC_PROTOCOL_VERSION}`,
        );
      }
      saveSessionDaemonConfig(this.config);
      this.openWebSocket();
      this.setStatus('connected', `v${health.daemon_version}`);
      return health;
    } catch (err) {
      const msg = err instanceof Error ? err.message : 'Не удалось подключиться к rune-daemon';
      this.setStatus('error', msg);
      throw err;
    }
  }

  disconnect(resetToPreview = true): void {
    if (this.ws) {
      try {
        this.ws.close(1000, 'client disconnect');
      } catch {
        // Ignore close race.
      }
      this.ws = null;
    }
    if (resetToPreview) {
      this.setStatus('preview');
    }
  }

  private openWebSocket(): void {
    const wsUrl = toWsUrl(this.config.baseUrl);
    const socket = new WebSocket(wsUrl, ['rune-ipc.v1', `rune-bearer.${this.config.token}`]);
    this.ws = socket;

    socket.onopen = () => {
      const handshake: ClientCommand = {
        type: 'handshake',
        client_name: 'rune-web',
        ipc_version: IPC_PROTOCOL_VERSION,
      };
      socket.send(JSON.stringify(handshake));
    };

    socket.onmessage = (evt) => {
      try {
        const parsed = JSON.parse(String(evt.data)) as DaemonEvent;
        this.emitEvent(parsed);
      } catch {
        // Ignore malformed frame.
      }
    };

    socket.onerror = () => {
      if (this.ws === socket) {
        this.setStatus('error', 'Соединение WebSocket с rune-daemon прервано');
      }
    };

    socket.onclose = () => {
      if (this.ws === socket) {
        this.ws = null;
        if (this.status === 'connected') {
          this.setStatus('preview', 'Демон отключён — автономное превью');
        }
      }
    };
  }

  async sendCommand(cmd: ClientCommand): Promise<DaemonEvent[]> {
    const base = normalizeBaseUrl(this.config.baseUrl);
    const resp = await fetch(`${base}/v1/command`, {
      method: 'POST',
      headers: {
        Authorization: `Bearer ${this.config.token}`,
        'Content-Type': 'application/json',
      },
      body: JSON.stringify(cmd),
    });

    if (resp.status === 401 || resp.status === 403) {
      throw new Error('Ошибка авторизации IPC (401/403)');
    }

    const events = (await resp.json()) as DaemonEvent[];
    for (const ev of events) {
      this.emitEvent(ev);
    }
    return events;
  }
}

export const daemonClient = new RuneDaemonClient();
