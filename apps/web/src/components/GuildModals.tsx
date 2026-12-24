import React, { useState } from 'react';
import {
  Check,
  Copy,
  FileArchive,
  Globe,
  Hash,
  Radio,
  Server,
  UserPlus,
  Volume2,
  X,
} from 'lucide-react';
import {
  ChannelKind,
  Contact,
  Guild,
  LargeFileStrategyChoice,
  NodeDescriptor,
  PRIVACY_META,
  PrivacyLevel,
} from '../types/rune';
import { PrivacyIcon } from './PrivacyIcon';
import { AvatarMark, RunicQrSvg } from './RuneEmblem';

/* ==========================================================================
   1. Create Channel Modal
   ========================================================================== */

interface CreateChannelModalProps {
  guildName: string;
  initialKind?: ChannelKind;
  onClose: () => void;
  onCreateChannel: (name: string, kind: ChannelKind, privacyType: PrivacyLevel) => void;
}

const CHANNEL_PRIVACY_LEVELS: PrivacyLevel[] = ['common', 'shadow', 'secret', 'super_secret'];

export const CreateChannelModal: React.FC<CreateChannelModalProps> = ({
  guildName,
  initialKind = 'text',
  onClose,
  onCreateChannel,
}) => {
  const [name, setName] = useState('');
  const [kind, setKind] = useState<ChannelKind>(initialKind);
  const [privacyType, setPrivacyType] = useState<PrivacyLevel>('common');

  const handleSubmit = (e: React.FormEvent) => {
    e.preventDefault();
    const cleaned = name
      .trim()
      .toLowerCase()
      .replace(/\s+/g, '-')
      .replace(/[^a-zа-яё0-9_-]/gi, '');
    if (!cleaned) return;
    onCreateChannel(kind === 'voice' ? name.trim() : cleaned, kind, privacyType);
    onClose();
  };

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div className="modal-card" onClick={(e) => e.stopPropagation()}>
        <div className="modal-head">
          <div>
            <h2 className="modal-title">Новый канал</h2>
            <div style={{ fontSize: 12, color: 'var(--text-muted)', marginTop: 2 }}>
              Гильдия «{guildName}»
            </div>
          </div>
          <button type="button" className="icon-btn" onClick={onClose} aria-label="Закрыть">
            <X size={16} />
          </button>
        </div>

        <form onSubmit={handleSubmit} style={{ display: 'flex', flexDirection: 'column', gap: 16 }}>
          <div>
            <div className="nav-section-title" style={{ paddingLeft: 2, marginBottom: 8 }}>
              Тип канала
            </div>
            <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 8 }}>
              <button
                type="button"
                className="selectable-row"
                onClick={() => setKind('text')}
                style={{
                  borderColor: kind === 'text' ? 'var(--gold-border)' : 'var(--border)',
                  background: kind === 'text' ? 'var(--gold-soft)' : 'var(--bg-canvas)',
                }}
              >
                <Hash size={15} color={kind === 'text' ? 'var(--gold-hover)' : 'var(--text-muted)'} />
                <div>
                  <div style={{ fontSize: 13, fontWeight: 500, color: 'var(--text-strong)' }}>
                    Текстовый
                  </div>
                  <div style={{ fontSize: 11.5, color: 'var(--text-muted)' }}>Сообщения и файлы</div>
                </div>
              </button>

              <button
                type="button"
                className="selectable-row"
                onClick={() => setKind('voice')}
                style={{
                  borderColor: kind === 'voice' ? 'var(--gold-border)' : 'var(--border)',
                  background: kind === 'voice' ? 'var(--gold-soft)' : 'var(--bg-canvas)',
                }}
              >
                <Volume2
                  size={15}
                  color={kind === 'voice' ? 'var(--gold-hover)' : 'var(--text-muted)'}
                />
                <div>
                  <div style={{ fontSize: 13, fontWeight: 500, color: 'var(--text-strong)' }}>
                    Голосовой
                  </div>
                  <div style={{ fontSize: 11.5, color: 'var(--text-muted)' }}>P2P / SFU Opus</div>
                </div>
              </button>
            </div>
          </div>

          <div>
            <div className="nav-section-title" style={{ paddingLeft: 2, marginBottom: 6 }}>
              Название
            </div>
            <input
              className="field-input"
              value={name}
              onChange={(e) => setName(e.target.value)}
              placeholder={kind === 'text' ? 'например, релизы' : 'например, Созвон команды'}
              autoFocus
            />
          </div>

          {kind === 'text' && (
            <div>
              <div className="nav-section-title" style={{ paddingLeft: 2, marginBottom: 8 }}>
                Уровень приватности канала
              </div>
              <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 7 }}>
                {CHANNEL_PRIVACY_LEVELS.map((lvl) => {
                  const meta = PRIVACY_META[lvl];
                  const active = privacyType === lvl;
                  return (
                    <button
                      type="button"
                      key={lvl}
                      className="selectable-row"
                      style={{
                        padding: '8px 10px',
                        borderColor: active ? meta.colorVar : 'var(--border)',
                        background: active ? 'var(--bg-active)' : 'var(--bg-canvas)',
                      }}
                      onClick={() => setPrivacyType(lvl)}
                    >
                      <PrivacyIcon level={lvl} size={13} />
                      <span style={{ fontSize: 12.5, color: 'var(--text-strong)' }}>
                        {meta.shortTitle}
                      </span>
                    </button>
                  );
                })}
              </div>
            </div>
          )}

          <div style={{ display: 'flex', justifyContent: 'flex-end', gap: 8, marginTop: 4 }}>
            <button type="button" className="btn-ghost" onClick={onClose}>
              Отмена
            </button>
            <button type="submit" className="btn-primary" disabled={!name.trim()}>
              Создать канал
            </button>
          </div>
        </form>
      </div>
    </div>
  );
};

/* ==========================================================================
   2. Guild Invite Modal (Runic QR + Invite Link + Direct Contact Invite)
   ========================================================================== */

interface GuildInviteModalProps {
  guild: Guild;
  contacts: Contact[];
  onClose: () => void;
  onInviteContact: (contact: Contact) => void;
  onNotify: (msg: string) => void;
}

export const GuildInviteModal: React.FC<GuildInviteModalProps> = ({
  guild,
  contacts,
  onClose,
  onInviteContact,
  onNotify,
}) => {
  const [copied, setCopied] = useState(false);
  const [invitedIds, setInvitedIds] = useState<string[]>([]);

  const inviteLink = `rune://guild/${guild.id}@${guild.primaryNode}`;
  const memberIds = new Set(guild.members.map((m) => m.id));
  const invitableContacts = contacts.filter((c) => !memberIds.has(c.id));

  const handleCopy = () => {
    navigator.clipboard?.writeText(inviteLink).catch(() => {});
    setCopied(true);
    onNotify('Руна приглашения в гильдию скопирована');
    window.setTimeout(() => setCopied(false), 1600);
  };

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div className="modal-card" onClick={(e) => e.stopPropagation()}>
        <div className="modal-head">
          <div>
            <h2 className="modal-title">Пригласить в «{guild.name}»</h2>
            <div style={{ fontSize: 12, color: 'var(--text-muted)', marginTop: 2 }}>
              Доступ: {guild.joinPolicy} · {guild.primaryNode}
            </div>
          </div>
          <button type="button" className="icon-btn" onClick={onClose} aria-label="Закрыть">
            <X size={16} />
          </button>
        </div>

        <div className="qr-frame" style={{ padding: 16 }}>
          <RunicQrSvg value={inviteLink} size={172} />
          <div className="mono-copy-strip" style={{ marginTop: 14, width: '100%' }}>
            <span className="mono-copy-text">{inviteLink}</span>
            <button
              type="button"
              className="btn-primary"
              style={{ height: 30, padding: '0 12px', fontSize: 12 }}
              onClick={handleCopy}
            >
              {copied ? <Check size={13} /> : <Copy size={13} />}
              <span>{copied ? 'Скопировано' : 'Копировать'}</span>
            </button>
          </div>
        </div>

        {invitableContacts.length > 0 && (
          <div style={{ marginTop: 16 }}>
            <div className="nav-section-title" style={{ paddingLeft: 2, marginBottom: 8 }}>
              Пригласить напрямую (MLS Welcome)
            </div>
            <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
              {invitableContacts.map((contact) => {
                const sent = invitedIds.includes(contact.id);
                return (
                  <div
                    key={contact.id}
                    className="selectable-row"
                    style={{ justifyContent: 'space-between', padding: '8px 12px' }}
                  >
                    <div style={{ display: 'flex', alignItems: 'center', gap: 10 }}>
                      <AvatarMark name={contact.displayName} size={28} />
                      <span style={{ fontSize: 13, color: 'var(--text-strong)' }}>
                        {contact.displayName}
                      </span>
                    </div>
                    <button
                      type="button"
                      className={sent ? 'btn-ghost' : 'btn-primary'}
                      style={{ height: 28, padding: '0 11px', fontSize: 12 }}
                      disabled={sent}
                      onClick={() => {
                        setInvitedIds((prev) => [...prev, contact.id]);
                        onInviteContact(contact);
                      }}
                    >
                      {sent ? (
                        <>
                          <Check size={12.5} />
                          <span>Отправлено</span>
                        </>
                      ) : (
                        <>
                          <UserPlus size={12.5} />
                          <span>Пригласить</span>
                        </>
                      )}
                    </button>
                  </div>
                );
              })}
            </div>
          </div>
        )}
      </div>
    </div>
  );
};

/* ==========================================================================
   3. Large File Strategy Modal (File size > active node `max_stored_blob_bytes`)
   ========================================================================== */

interface LargeFileModalProps {
  filename: string;
  sizeLabel: string;
  sizeMb: number;
  nodeLimitMb: number;
  nodes: NodeDescriptor[];
  onClose: () => void;
  onConfirm: (strategy: LargeFileStrategyChoice, selectedNode?: NodeDescriptor) => void;
}

export const LargeFileModal: React.FC<LargeFileModalProps> = ({
  filename,
  sizeLabel,
  sizeMb,
  nodeLimitMb,
  nodes,
  onClose,
  onConfirm,
}) => {
  const eligibleNodes = nodes.filter((n) => n.maxBlobMb >= sizeMb);
  const [strategy, setStrategy] = useState<LargeFileStrategyChoice>('p2p_only');
  const [manualNodeId, setManualNodeId] = useState<string>(eligibleNodes[0]?.id ?? '');

  const selectedNode = eligibleNodes.find((n) => n.id === manualNodeId);

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div className="modal-card" onClick={(e) => e.stopPropagation()}>
        <div className="modal-head">
          <h2 className="modal-title">Тяжёлый файл</h2>
          <button type="button" className="icon-btn" onClick={onClose} aria-label="Закрыть">
            <X size={16} />
          </button>
        </div>

        <div className="large-file-summary">
          <div className="file-icon">
            <FileArchive size={16} />
          </div>
          <div style={{ minWidth: 0, flex: 1 }}>
            <div className="file-name">{filename}</div>
            <div className="file-size">
              {sizeLabel} · лимит текущей ноды {nodeLimitMb} МБ
            </div>
          </div>
        </div>

        <p style={{ margin: '12px 0 14px', fontSize: 12.5, color: 'var(--text-muted)' }}>
          Файл превышает порог хранения текущей ноды. Выберите способ зашифрованной доставки:
        </p>

        <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
          <button
            type="button"
            className="selectable-row"
            onClick={() => setStrategy('p2p_only')}
            style={{
              borderColor: strategy === 'p2p_only' ? 'var(--priv-shadow)' : 'var(--border)',
              background: strategy === 'p2p_only' ? 'var(--bg-active)' : 'var(--bg-canvas)',
            }}
          >
            <span className="strategy-icon-circle" style={{ borderColor: 'var(--priv-shadow)' }}>
              <Radio size={14} color="var(--priv-shadow)" />
            </span>
            <div style={{ minWidth: 0 }}>
              <div style={{ fontSize: 13.5, fontWeight: 500, color: 'var(--text-strong)' }}>
                Прямо по P2P (без сохранения на ноде)
              </div>
              <div style={{ fontSize: 12, color: 'var(--text-muted)', marginTop: 1 }}>
                0 байт на сервере · прямая передача через iroh-blobs
              </div>
            </div>
          </button>

          <button
            type="button"
            className="selectable-row"
            onClick={() => setStrategy('auto_public_node')}
            style={{
              borderColor: strategy === 'auto_public_node' ? 'var(--gold-border)' : 'var(--border)',
              background: strategy === 'auto_public_node' ? 'var(--bg-active)' : 'var(--bg-canvas)',
            }}
          >
            <span className="strategy-icon-circle" style={{ borderColor: 'var(--gold-border)' }}>
              <Globe size={14} color="var(--gold-hover)" />
            </span>
            <div style={{ minWidth: 0 }}>
              <div style={{ fontSize: 13.5, fontWeight: 500, color: 'var(--text-strong)' }}>
                Автовыбор ноды с запасом места
              </div>
              <div style={{ fontSize: 12, color: 'var(--text-muted)', marginTop: 1 }}>
                В истории сохранится зашифрованная ссылка-указатель на blob
              </div>
            </div>
          </button>

          <button
            type="button"
            className="selectable-row"
            disabled={eligibleNodes.length === 0}
            onClick={() => setStrategy('manual_node')}
            style={{
              borderColor: strategy === 'manual_node' ? 'var(--gold-border)' : 'var(--border)',
              background: strategy === 'manual_node' ? 'var(--bg-active)' : 'var(--bg-canvas)',
              opacity: eligibleNodes.length === 0 ? 0.45 : 1,
            }}
          >
            <span className="strategy-icon-circle">
              <Server size={14} color="var(--text-secondary)" />
            </span>
            <div style={{ minWidth: 0 }}>
              <div style={{ fontSize: 13.5, fontWeight: 500, color: 'var(--text-strong)' }}>
                Выбрать доверенную ноду вручную
              </div>
              <div style={{ fontSize: 12, color: 'var(--text-muted)', marginTop: 1 }}>
                {eligibleNodes.length > 0
                  ? `Подходит узлов: ${eligibleNodes.length}`
                  : 'Нет известных нод с достаточным лимитом'}
              </div>
            </div>
          </button>
        </div>

        {strategy === 'manual_node' && eligibleNodes.length > 0 && (
          <div style={{ marginTop: 12, display: 'flex', flexDirection: 'column', gap: 6 }}>
            {eligibleNodes.map((node) => {
              const active = node.id === manualNodeId;
              return (
                <button
                  type="button"
                  key={node.id}
                  className="selectable-row"
                  style={{
                    padding: '8px 11px',
                    justifyContent: 'space-between',
                    borderColor: active ? 'var(--gold-border)' : 'var(--border)',
                  }}
                  onClick={() => setManualNodeId(node.id)}
                >
                  <span style={{ fontSize: 12.5, color: 'var(--text-strong)' }}>
                    {node.name}{' '}
                    <span style={{ color: 'var(--text-muted)', fontFamily: 'var(--font-mono)' }}>
                      ({node.address})
                    </span>
                  </span>
                  <span style={{ fontSize: 11.5, fontFamily: 'var(--font-mono)', color: 'var(--gold-hover)' }}>
                    ≤{node.maxBlobMb} МБ
                  </span>
                </button>
              );
            })}
          </div>
        )}

        <div style={{ marginTop: 20, display: 'flex', justifyContent: 'flex-end', gap: 8 }}>
          <button type="button" className="btn-ghost" onClick={onClose}>
            Отмена
          </button>
          <button
            type="button"
            className="btn-primary"
            disabled={strategy === 'manual_node' && !selectedNode}
            onClick={() => onConfirm(strategy, selectedNode)}
          >
            Отправить файл
          </button>
        </div>
      </div>
    </div>
  );
};
