import React, { useEffect, useState } from 'react';
import {
  Check,
  Copy,
  Globe,
  Plus,
  RefreshCw,
  Server,
  Star,
  Trash2,
  X,
} from 'lucide-react';
import { useI18n } from '../i18n';
import { NodeDescriptor } from '../types/rune';

interface NodesModalProps {
  nodes: NodeDescriptor[];
  onConnectNode: (link: string) => Promise<void>;
  onSetPrimaryNode: (nodeId: string) => Promise<void>;
  onRemoveNode: (nodeId: string) => Promise<void>;
  onProbeAllNodes: () => Promise<void>;
  onSyncNow: () => Promise<void>;
  onClose: () => void;
  onNotify: (msg: string) => void;
}

export const NodesModal: React.FC<NodesModalProps> = ({
  nodes,
  onConnectNode,
  onSetPrimaryNode,
  onRemoveNode,
  onProbeAllNodes,
  onSyncNow,
  onClose,
  onNotify,
}) => {
  const { locale, t } = useI18n();
  const [linkInput, setLinkInput] = useState('');
  const [busy, setBusy] = useState(false);
  const [syncing, setSyncing] = useState(false);
  const [copiedId, setCopiedId] = useState<string | null>(null);

  useEffect(() => {
    void onProbeAllNodes();
  }, [onProbeAllNodes]);

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    const cleaned = linkInput.trim();
    if (!cleaned) return;
    setBusy(true);
    try {
      await onConnectNode(cleaned);
      setLinkInput('');
    } finally {
      setBusy(false);
    }
  };

  const handleSync = async () => {
    setSyncing(true);
    try {
      await onSyncNow();
      await onProbeAllNodes();
    } finally {
      setSyncing(false);
    }
  };

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div
        className="modal-card wide"
        role="dialog"
        aria-modal="true"
        aria-label={locale === 'en' ? 'Connected Nodes' : 'Подключённые ноды'}
        onClick={(e) => e.stopPropagation()}
      >
        <div className="modal-head nodes-modal-head">
          <div style={{ display: 'flex', alignItems: 'center', gap: 9, minWidth: 0 }}>
            <Server size={16} color="var(--gold-hover)" style={{ flexShrink: 0 }} />
            <h2 className="modal-title" style={{ overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
              {locale === 'en' ? 'Connected Nodes' : 'Подключённые ноды'}
            </h2>
          </div>
          <div style={{ display: 'flex', alignItems: 'center', gap: 6, flexShrink: 0 }}>
            <button
              type="button"
              className="btn-ghost nodes-sync-btn"
              style={{ height: 29, padding: '0 10px', fontSize: 12 }}
              disabled={syncing}
              onClick={() => void handleSync()}
              title={locale === 'en' ? 'Sync' : 'Синхронизация'}
            >
              <RefreshCw size={12.5} className={syncing ? 'spin' : undefined} />
              <span className="nodes-sync-label">{locale === 'en' ? 'Sync' : 'Синхронизация'}</span>
            </button>
            <button type="button" className="icon-btn" onClick={onClose} aria-label={t('close')}>
              <X size={16} />
            </button>
          </div>
        </div>

        <p style={{ margin: '0 0 14px', fontSize: 12.5, color: 'var(--text-muted)', lineHeight: 1.5 }}>
          {locale === 'en'
            ? 'Connect any public or private rune-node using a rune://node/... link or direct address (e.g. 77.239.127.114:8445). The primary node handles guilds, Common DMs, and encrypted vault sync.'
            : 'Подключите любую публичную или приватную rune-node по ссылке rune://node/... или напрямую по адресу (например, 77.239.127.114:8445). Основная нода используется по умолчанию для гильдий, обычных ЛС и групп.'}
        </p>

        <form
          onSubmit={(e) => void handleSubmit(e)}
          className="nodes-connect-form"
        >
          <input
            className="field-input"
            style={{ flex: 1, height: 36, fontSize: 12.5, fontFamily: 'var(--font-mono)' }}
            value={linkInput}
            onChange={(e) => setLinkInput(e.target.value)}
            placeholder={
              locale === 'en'
                ? 'rune://node/... or http://ip:8445'
                : 'rune://node/... или http://ip:8445'
            }
            autoFocus
          />
          <button
            type="submit"
            className="btn-primary"
            style={{ height: 36, padding: '0 14px', fontSize: 12.5, whiteSpace: 'nowrap' }}
            disabled={busy || !linkInput.trim()}
          >
            <Plus size={14} />
            <span>
              {busy
                ? locale === 'en'
                  ? 'Connecting…'
                  : 'Подключение…'
                : locale === 'en'
                  ? 'Connect Node'
                  : 'Подключить ноду'}
            </span>
          </button>
        </form>

        {!nodes.some(
          (n) => n.address.includes('77.239.127.114') || n.name.includes('77.239.127.114'),
        ) && (
          <div style={{ marginBottom: 14 }}>
            <button
              type="button"
              className="btn-ghost"
              style={{
                width: '100%',
                height: 34,
                fontSize: 12,
                justifyContent: 'center',
                borderColor: 'var(--gold-border)',
                color: 'var(--gold-hover)',
              }}
              disabled={busy}
              onClick={() => {
                setBusy(true);
                void onConnectNode('http://77.239.127.114:8445').finally(() => setBusy(false));
              }}
            >
              <Globe size={13} />
              <span>
                {locale === 'en'
                  ? 'Connect Public Rune Node (77.239.127.114:8445)'
                  : 'Подключить публичную ноду Rune (77.239.127.114:8445)'}
              </span>
            </button>
          </div>
        )}

        <div className="nav-section-title" style={{ paddingLeft: 0, marginBottom: 8 }}>
          {locale === 'en' ? 'ACTIVE NODES' : 'ПОДКЛЮЧЁННЫЕ УЗЛЫ'} ({nodes.length})
        </div>

        <div style={{ display: 'flex', flexDirection: 'column', gap: 8, maxHeight: 340, overflowY: 'auto' }}>
          {nodes.length === 0 && (
            <div style={{ padding: '24px 0', textAlign: 'center', fontSize: 12.5, color: 'var(--text-muted)' }}>
              {locale === 'en'
                ? 'No nodes connected yet. Paste a rune://node/... link above.'
                : 'Ноды ещё не подключены. Вставьте ссылку rune://node/... выше.'}
            </div>
          )}

          {nodes.map((node) => {
            const isOnline = node.reachable !== false;
            const isPrimary = Boolean(node.isHome);
            return (
              <div
                key={node.id}
                style={{
                  display: 'flex',
                  alignItems: 'center',
                  justifyContent: 'space-between',
                  gap: 12,
                  padding: '11px 13px',
                  borderRadius: 12,
                  border: `1px solid ${isPrimary ? 'var(--gold-border)' : 'var(--border)'}`,
                  background: isPrimary ? 'var(--gold-soft)' : 'var(--bg-canvas)',
                }}
              >
                <div style={{ minWidth: 0, flex: 1 }}>
                  <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
                    <span
                      className={`inline-status-dot ${isOnline ? 'online' : 'offline'}`}
                      title={isOnline ? 'Online' : 'Offline'}
                    />
                    <span style={{ fontSize: 13.5, fontWeight: 500, color: 'var(--text-strong)' }}>
                      {node.name}
                    </span>
                    {isPrimary && (
                      <span
                        style={{
                          fontSize: 10.5,
                          padding: '2px 7px',
                          borderRadius: 9999,
                          border: '1px solid var(--gold-border)',
                          color: 'var(--gold-hover)',
                        }}
                      >
                        {locale === 'en' ? 'Primary' : 'Основная'}
                      </span>
                    )}
                    <span
                      style={{
                        display: 'inline-flex',
                        alignItems: 'center',
                        gap: 4,
                        fontSize: 11,
                        color: 'var(--text-muted)',
                      }}
                    >
                      <Globe size={11} />
                      {node.mode === 'private'
                        ? locale === 'en'
                          ? 'Private'
                          : 'Приватная'
                        : locale === 'en'
                          ? 'Public'
                          : 'Публичная'}
                    </span>
                  </div>

                  <div
                    style={{
                      marginTop: 4,
                      fontSize: 11.5,
                      fontFamily: 'var(--font-mono)',
                      color: 'var(--text-muted)',
                      overflow: 'hidden',
                      textOverflow: 'ellipsis',
                      whiteSpace: 'nowrap',
                    }}
                  >
                    {node.address}
                    {node.reachable === true
                      ? ` · ${node.pingMs} ${t('msUnit')} · ${t('upToWord')} ${node.maxBlobMb} ${t('mbUnit')}${
                          typeof node.maxGuilds === 'number' && node.maxGuilds > 0
                            ? ` · ${node.currentGuilds ?? 0}/${node.maxGuilds} ${locale === 'en' ? 'guilds' : 'гильдий'}`
                            : ''
                        }`
                      : node.reachable === false
                        ? ` · ${locale === 'en' ? 'Unreachable' : 'Недоступна'}${node.lastError ? ` (${node.lastError})` : ''}`
                        : ` · ${t('upToWord')} ${node.maxBlobMb} ${t('mbUnit')}`}
                  </div>
                </div>

                <div style={{ display: 'flex', alignItems: 'center', gap: 6, flexShrink: 0 }}>
                  {!isPrimary && (
                    <button
                      type="button"
                      className="btn-ghost"
                      style={{ height: 28, padding: '0 10px', fontSize: 11.5 }}
                      onClick={() => void onSetPrimaryNode(node.id)}
                      title={locale === 'en' ? 'Use as primary node' : 'Сделать основной нодой'}
                    >
                      <Star size={12} />
                      <span>{locale === 'en' ? 'Primary' : 'Основная'}</span>
                    </button>
                  )}

                  {node.runeLink && (
                    <button
                      type="button"
                      className="icon-btn"
                      style={{ width: 28, height: 28 }}
                      title={locale === 'en' ? 'Copy rune://node link' : 'Скопировать ссылку rune://node'}
                      onClick={() => {
                        navigator.clipboard?.writeText(node.runeLink!).catch(() => {});
                        setCopiedId(node.id);
                        onNotify(locale === 'en' ? 'Node link copied' : 'Ссылка на ноду скопирована');
                        window.setTimeout(() => setCopiedId(null), 1500);
                      }}
                    >
                      {copiedId === node.id ? <Check size={13} color="var(--gold-hover)" /> : <Copy size={13} />}
                    </button>
                  )}

                  <button
                    type="button"
                    className="icon-btn"
                    style={{ width: 28, height: 28 }}
                    title={locale === 'en' ? 'Disconnect node' : 'Отключить ноду'}
                    onClick={() => void onRemoveNode(node.id)}
                  >
                    <Trash2 size={13} />
                  </button>
                </div>
              </div>
            );
          })}
        </div>
      </div>
    </div>
  );
};
