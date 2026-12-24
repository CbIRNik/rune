import React, { useState } from 'react';
import { Fingerprint } from 'lucide-react';
import { LocalProfile } from '../types/rune';
import { AvatarMark, RuneBrandMark } from './RuneEmblem';

interface LockScreenProps {
  profiles: LocalProfile[];
  activeProfileId: string;
  onUnlock: (profileId: string) => void;
}

export const LockScreen: React.FC<LockScreenProps> = ({
  profiles,
  activeProfileId,
  onUnlock,
}) => {
  const [selectedId, setSelectedId] = useState(activeProfileId);
  const [password, setPassword] = useState('');

  const selected = profiles.find((p) => p.id === selectedId) ?? profiles[0];

  const handleSubmit = (e: React.FormEvent) => {
    e.preventDefault();
    onUnlock(selected.id);
  };

  return (
    <div className="lock-screen">
      <form className="lock-card" onSubmit={handleSubmit}>
        <div className="lock-brand">
          <div className="lock-aura" aria-hidden="true" />
          <RuneBrandMark size={40} />
          <h1 className="lock-wordmark">RUNE</h1>
        </div>

        <div className="profile-switch">
          {profiles.map((profile) => {
            const active = profile.id === selected.id;
            return (
              <button
                type="button"
                key={profile.id}
                className={`profile-btn ${active ? 'active' : ''}`}
                onClick={() => setSelectedId(profile.id)}
              >
                <AvatarMark name={profile.displayName} size={28} />
                <span style={{ fontSize: 13, fontWeight: 500, color: 'var(--text-strong)' }}>
                  {profile.displayName}
                </span>
              </button>
            );
          })}
        </div>

        <input
          type="password"
          className="field-input"
          value={password}
          onChange={(e) => setPassword(e.target.value)}
          placeholder="Пароль устройства"
          autoFocus
        />

        <div style={{ display: 'flex', gap: 8, marginTop: 12 }}>
          <button type="submit" className="btn-primary" style={{ flex: 1 }}>
            Войти
          </button>
          {selected.biometricEnabled && (
            <button
              type="button"
              className="btn-ghost"
              onClick={() => onUnlock(selected.id)}
              title="Touch ID"
            >
              <Fingerprint size={16} color="var(--gold)" />
            </button>
          )}
        </div>

        <div
          style={{
            marginTop: 18,
            paddingTop: 14,
            borderTop: '1px solid var(--border)',
            display: 'flex',
            justifyContent: 'space-between',
            fontSize: 12,
            color: 'var(--text-muted)',
          }}
        >
          <span>Восстановить доступ</span>
          <span>Подключить по QR</span>
        </div>
      </form>
    </div>
  );
};
