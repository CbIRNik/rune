/**
 * Lazy-loaded overlay dialogs & cards extracted from `App.tsx`:
 * - Guild Member Profile Card
 * - Friend Profile Viewer Modal
 * - Guild Member "Write Message" Chooser
 * - Add Friend to Existing Group / Create Group Chooser
 * - Prompt Input Modal
 * - Delete DM Chat Confirmation Modal
 * - Incoming Call Alert Banner
 */

import React from 'react';
import {
  MessageSquare,
  Phone,
  PhoneOff,
  Plus,
  Shield,
  Trash2,
  UserMinus,
  UserPlus,
  Users,
  X,
} from 'lucide-react';
import { isHex64 } from '../api/daemonClient';
import { useI18n } from '../i18n';
import type { IncomingCallInvite } from '../media/voiceRtc';
import type {
  Contact,
  DirectChat,
  GroupChat,
  Guild,
  GuildMember,
} from '../types/rune';
import { PrivacyIcon } from './PrivacyIcon';
import { ProfileCard } from './ProfileCard';

export interface PromptModalState {
  title: string;
  description?: string;
  placeholder?: string;
  inputType?: 'text' | 'password';
  confirmLabel?: string;
  allowEmpty?: boolean;
  onSubmit: (value: string) => void | Promise<void>;
}

export interface AppInlineModalsProps {
  inspectedMember: GuildMember | null;
  inspectedFriend: Contact | null;
  messageTargetMember: GuildMember | null;
  addFriendToGroupTarget: Contact | null;
  promptModal: PromptModalState | null;
  promptInputValue: string;
  confirmDeleteChat: DirectChat | null;
  incomingCallInvite: IncomingCallInvite | null;

  activeGuild: Guild | null;
  contacts: Contact[];
  dmChats: DirectChat[];
  groups: GroupChat[];
  privacyModesEnabled: boolean;

  onCloseInspectedMember: () => void;
  onCloseInspectedFriend: () => void;
  onCloseMessageTargetMember: () => void;
  onCloseAddFriendToGroupTarget: () => void;
  onClosePromptModal: () => void;
  onPromptInputChange: (val: string) => void;
  onCloseConfirmDeleteChat: () => void;

  onOpenFlatFriendDm: (contact: Contact) => void;
  onOpenDmChat: (chatId: string, mobileToChat?: boolean) => void;
  onOpenNewChatForPeer: (peerId: string) => void;
  onOpenMessageTargetMember: (member: GuildMember) => void;
  onAddTemporaryContactAndOpenNewChat: (contact: Contact) => void;
  onCycleMemberRole: (member: GuildMember) => void;
  onBanMember: (member: GuildMember) => void;
  onStartFriendCall: (friend: Contact, existingDm?: DirectChat) => void;
  onOpenAddFriendToGroup: (friend: Contact) => void;
  onOpenConfirmDeleteChat: (chat: DirectChat) => void;
  onInviteToGroup: (groupId: string, contact: Contact) => void;
  onCreateGroupWithFriend: (friendId: string) => void;
  onConfirmDeleteDmChat: (chat: DirectChat) => void;
  onAcceptIncomingCall: (invite: IncomingCallInvite) => void;
  onDeclineIncomingCall: (invite: IncomingCallInvite) => void;
}

export const AppInlineModals: React.FC<AppInlineModalsProps> = ({
  inspectedMember,
  inspectedFriend,
  messageTargetMember,
  addFriendToGroupTarget,
  promptModal,
  promptInputValue,
  confirmDeleteChat,
  incomingCallInvite,
  activeGuild,
  contacts,
  dmChats,
  groups,
  privacyModesEnabled,
  onCloseInspectedMember,
  onCloseInspectedFriend,
  onCloseMessageTargetMember,
  onCloseAddFriendToGroupTarget,
  onClosePromptModal,
  onPromptInputChange,
  onCloseConfirmDeleteChat,
  onOpenFlatFriendDm,
  onOpenDmChat,
  onOpenNewChatForPeer,
  onOpenMessageTargetMember,
  onAddTemporaryContactAndOpenNewChat,
  onCycleMemberRole,
  onBanMember,
  onStartFriendCall,
  onOpenAddFriendToGroup,
  onOpenConfirmDeleteChat,
  onInviteToGroup,
  onCreateGroupWithFriend,
  onConfirmDeleteDmChat,
  onAcceptIncomingCall,
  onDeclineIncomingCall,
}) => {
  const { locale, t, privacyMeta } = useI18n();

  return (
    <>
      {inspectedMember && (
        <div className="modal-backdrop" onClick={onCloseInspectedMember}>
          <div
            style={{
              position: 'relative',
              width: '100%',
              maxWidth: 408,
              animation: 'modalCardIn 0.24s var(--ease-out)',
            }}
            onClick={(e) => e.stopPropagation()}
          >
            <button
              type="button"
              className="icon-btn member-card-close"
              onClick={onCloseInspectedMember}
              aria-label={t('close')}
            >
              <X size={15} />
            </button>
            <ProfileCard
              displayName={inspectedMember.displayName}
              title={inspectedMember.title}
              bio={inspectedMember.bio}
              avatarUrl={inspectedMember.avatarUrl}
              status={inspectedMember.status}
              devices={inspectedMember.devices}
              crystalSeed={inspectedMember.id}
              footerAction={
                <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
                  <button
                    type="button"
                    className="btn-primary"
                    style={{ width: '100%' }}
                    onClick={() => {
                      const existingContact = contacts.find(
                        (c) => c.id === inspectedMember.id || c.runeId === inspectedMember.id,
                      );
                      const peerPrivacyActive = Boolean(
                        privacyModesEnabled && existingContact?.privacyModesEnabled,
                      );
                      if (!peerPrivacyActive) {
                        onOpenFlatFriendDm(
                          existingContact ?? {
                            id: inspectedMember.id,
                            runeId: isHex64(inspectedMember.id) ? inspectedMember.id : undefined,
                            displayName: inspectedMember.displayName,
                            avatarUrl: inspectedMember.avatarUrl,
                            status: inspectedMember.status,
                            devices: inspectedMember.devices,
                          },
                        );
                        onCloseInspectedMember();
                        return;
                      }
                      const existingWithPeer = dmChats.filter(
                        (c) =>
                          c.peerId === inspectedMember.id || c.peerRuneId === inspectedMember.id,
                      );
                      if (existingWithPeer.length === 1) {
                        onOpenDmChat(existingWithPeer[0].id);
                        onCloseInspectedMember();
                      } else {
                        onOpenMessageTargetMember(inspectedMember);
                        onCloseInspectedMember();
                      }
                    }}
                  >
                    <MessageSquare size={14} />
                    <span>{t('sendMessageBtn')}</span>
                  </button>

                  {activeGuild?.isOwner && (
                    <div className="member-mod-row">
                      <button
                        type="button"
                        className="btn-ghost"
                        style={{ flex: 1, height: 32, fontSize: 12 }}
                        onClick={() => onCycleMemberRole(inspectedMember)}
                      >
                        <Shield size={12.5} />
                        <span>{t('changeRoleBtn')}</span>
                      </button>
                      <button
                        type="button"
                        className="btn-danger"
                        style={{ height: 32, fontSize: 12, padding: '0 12px' }}
                        onClick={() => onBanMember(inspectedMember)}
                        title={t('banMemberTitle')}
                      >
                        <UserMinus size={12.5} />
                        <span>{t('banMemberBtn')}</span>
                      </button>
                    </div>
                  )}
                </div>
              }
            />
          </div>
        </div>
      )}

      {inspectedFriend && (
        <div className="modal-backdrop" onClick={onCloseInspectedFriend}>
          <div
            style={{
              position: 'relative',
              width: '100%',
              maxWidth: 408,
              animation: 'modalCardIn 0.24s var(--ease-out)',
            }}
            onClick={(e) => e.stopPropagation()}
          >
            <button
              type="button"
              className="icon-btn member-card-close"
              onClick={onCloseInspectedFriend}
              aria-label={t('close')}
            >
              <X size={15} />
            </button>
            <ProfileCard
              displayName={inspectedFriend.petname || inspectedFriend.displayName}
              title={inspectedFriend.title || 'Rune'}
              bio={inspectedFriend.bio || ''}
              avatarUrl={inspectedFriend.avatarUrl}
              status={inspectedFriend.status}
              devices={inspectedFriend.devices}
              crystalSeed={inspectedFriend.runeId || inspectedFriend.id}
              footerAction={
                <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
                  <button
                    type="button"
                    className="btn-primary"
                    style={{ width: '100%' }}
                    onClick={() => {
                      const existing = dmChats.filter(
                        (c) =>
                          c.peerId === inspectedFriend.id ||
                          Boolean(
                            inspectedFriend.runeId &&
                              c.peerRuneId &&
                              c.peerRuneId === inspectedFriend.runeId,
                          ),
                      );
                      const peerPrivacyActive = Boolean(
                        privacyModesEnabled && inspectedFriend.privacyModesEnabled,
                      );
                      if (existing.length === 1) {
                        onOpenDmChat(existing[0].id, true);
                      } else if (!peerPrivacyActive) {
                        onOpenFlatFriendDm(inspectedFriend);
                      } else {
                        onOpenNewChatForPeer(inspectedFriend.id);
                      }
                      onCloseInspectedFriend();
                    }}
                  >
                    <MessageSquare size={14} />
                    <span>{t('sendMessageBtn')}</span>
                  </button>
                  <div className="member-mod-row">
                    <button
                      type="button"
                      className="btn-ghost"
                      style={{ flex: 1, height: 32, fontSize: 12 }}
                      onClick={() => {
                        const existing = dmChats.find(
                          (c) =>
                            c.peerId === inspectedFriend.id ||
                            Boolean(
                              inspectedFriend.runeId &&
                                c.peerRuneId &&
                                c.peerRuneId === inspectedFriend.runeId,
                            ),
                        );
                        onStartFriendCall(inspectedFriend, existing);
                        onCloseInspectedFriend();
                      }}
                    >
                      <Phone size={12.5} />
                      <span>{locale === 'en' ? 'Call' : 'Позвонить'}</span>
                    </button>
                    <button
                      type="button"
                      className="btn-ghost"
                      style={{ flex: 1, height: 32, fontSize: 12 }}
                      onClick={() => {
                        const target = inspectedFriend;
                        onCloseInspectedFriend();
                        onOpenAddFriendToGroup(target);
                      }}
                    >
                      <UserPlus size={12.5} />
                      <span>{locale === 'en' ? 'Add to group' : 'В группу'}</span>
                    </button>
                  </div>
                  {(() => {
                    const existingDm = dmChats.find(
                      (c) =>
                        c.peerId === inspectedFriend.id ||
                        Boolean(
                          inspectedFriend.runeId &&
                            c.peerRuneId &&
                            c.peerRuneId === inspectedFriend.runeId,
                        ),
                    );
                    if (!existingDm) return null;
                    return (
                      <button
                        type="button"
                        className="btn-ghost"
                        style={{ width: '100%', height: 32, fontSize: 12, color: '#e08b84' }}
                        onClick={() => {
                          onCloseInspectedFriend();
                          onOpenConfirmDeleteChat(existingDm);
                        }}
                      >
                        <Trash2 size={12.5} />
                        <span>{locale === 'en' ? 'Delete chat' : 'Удалить чат'}</span>
                      </button>
                    );
                  })()}
                </div>
              }
            />
          </div>
        </div>
      )}

      {messageTargetMember && (
        <div className="modal-backdrop" onClick={onCloseMessageTargetMember}>
          <div className="modal-card" onClick={(e) => e.stopPropagation()}>
            <div className="modal-head">
              <h2 className="modal-title">
                {locale === 'en'
                  ? `Message ${messageTargetMember.displayName}`
                  : `Написать: ${messageTargetMember.displayName}`}
              </h2>
              <button
                type="button"
                className="icon-btn"
                onClick={onCloseMessageTargetMember}
              >
                <X size={16} />
              </button>
            </div>

            {(() => {
              const peerChats = dmChats.filter(
                (c) =>
                  c.peerId === messageTargetMember.id ||
                  c.peerRuneId === messageTargetMember.id,
              );
              return (
                <div style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
                  {peerChats.length > 0 && (
                    <div>
                      <div className="nav-section-title" style={{ paddingLeft: 2, marginBottom: 6 }}>
                        {locale === 'en' ? 'Existing chats' : 'Существующие чаты'}
                      </div>
                      <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
                        {peerChats.map((chat, idx) => (
                          <button
                            key={chat.id}
                            type="button"
                            className="selectable-row"
                            style={{ padding: '9px 12px', justifyContent: 'space-between' }}
                            onClick={() => {
                              onOpenDmChat(chat.id);
                              onCloseMessageTargetMember();
                            }}
                          >
                            <div style={{ display: 'flex', alignItems: 'center', gap: 9 }}>
                              <PrivacyIcon level={chat.chatType} size={13.5} />
                              <span style={{ fontSize: 13, color: 'var(--text-strong)' }}>
                                {chat.localAlias ||
                                  chat.title ||
                                  (idx === 0
                                    ? locale === 'en'
                                      ? 'Main'
                                      : 'Основной'
                                    : `${locale === 'en' ? 'Chat' : 'Чат'} #${idx + 1}`)}
                              </span>
                            </div>
                            <span style={{ fontSize: 11.5, color: 'var(--text-muted)' }}>
                              {privacyMeta[chat.chatType].title}
                            </span>
                          </button>
                        ))}
                      </div>
                    </div>
                  )}

                  <button
                    type="button"
                    className="btn-primary"
                    style={{ width: '100%' }}
                    onClick={() => {
                      const target = messageTargetMember;
                      onCloseMessageTargetMember();
                      const existingContact = contacts.find(
                        (c) => c.id === target.id || c.runeId === target.id,
                      );
                      if (existingContact) {
                        onOpenNewChatForPeer(existingContact.id);
                      } else {
                        onAddTemporaryContactAndOpenNewChat({
                          id: target.id,
                          runeId: isHex64(target.id) ? target.id : undefined,
                          displayName: target.displayName,
                          avatarUrl: target.avatarUrl,
                          status: target.status,
                          devices: target.devices,
                        });
                      }
                    }}
                  >
                    <Plus size={14} />
                    <span>
                      {locale === 'en'
                        ? 'Create new chat (choose privacy level)'
                        : 'Создать новый чат (выбор приватности)'}
                    </span>
                  </button>
                </div>
              );
            })()}
          </div>
        </div>
      )}

      {addFriendToGroupTarget && (
        <div className="modal-backdrop" onClick={onCloseAddFriendToGroupTarget}>
          <div className="modal-card" onClick={(e) => e.stopPropagation()}>
            <div className="modal-head">
              <h2 className="modal-title">
                {locale === 'en'
                  ? `Add ${addFriendToGroupTarget.petname || addFriendToGroupTarget.displayName} to group`
                  : `Добавить в группу: ${addFriendToGroupTarget.petname || addFriendToGroupTarget.displayName}`}
              </h2>
              <button
                type="button"
                className="icon-btn"
                onClick={onCloseAddFriendToGroupTarget}
              >
                <X size={16} />
              </button>
            </div>

            {(() => {
              const eligibleGroups = groups.filter(
                (g) =>
                  !g.members.some(
                    (m) =>
                      m.id === addFriendToGroupTarget.id ||
                      m.id === addFriendToGroupTarget.runeId,
                  ),
              );
              return (
                <div style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
                  {eligibleGroups.length > 0 && (
                    <div>
                      <div className="nav-section-title" style={{ paddingLeft: 2, marginBottom: 6 }}>
                        {locale === 'en' ? 'Existing groups' : 'Существующие группы'}
                      </div>
                      <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
                        {eligibleGroups.map((g) => (
                          <button
                            key={g.id}
                            type="button"
                            className="selectable-row"
                            style={{ padding: '9px 12px', justifyContent: 'space-between' }}
                            onClick={() => {
                              onInviteToGroup(g.id, addFriendToGroupTarget);
                              onCloseAddFriendToGroupTarget();
                            }}
                          >
                            <div style={{ display: 'flex', alignItems: 'center', gap: 9 }}>
                              <Users size={14} color="var(--gold-hover)" />
                              <span style={{ fontSize: 13, color: 'var(--text-strong)' }}>
                                {g.localAlias || g.name}
                              </span>
                            </div>
                            <UserPlus size={13} color="var(--gold-hover)" />
                          </button>
                        ))}
                      </div>
                    </div>
                  )}

                  <button
                    type="button"
                    className="btn-primary"
                    style={{ width: '100%' }}
                    onClick={() => {
                      const targetId = addFriendToGroupTarget.id;
                      onCloseAddFriendToGroupTarget();
                      onCreateGroupWithFriend(targetId);
                    }}
                  >
                    <Plus size={14} />
                    <span>
                      {locale === 'en' ? 'Create new group with friend' : 'Создать новую группу'}
                    </span>
                  </button>
                </div>
              );
            })()}
          </div>
        </div>
      )}

      {promptModal && (
        <div className="modal-backdrop" onClick={onClosePromptModal}>
          <form
            className="modal-card"
            style={{ maxWidth: 420 }}
            onClick={(e) => e.stopPropagation()}
            onSubmit={(e) => {
              e.preventDefault();
              if (!promptModal.allowEmpty && !promptInputValue.trim()) return;
              const current = promptModal;
              const val = promptInputValue;
              onClosePromptModal();
              void current.onSubmit(val);
            }}
          >
            <div className="modal-head">
              <h2 className="modal-title">{promptModal.title}</h2>
              <button
                type="button"
                className="icon-btn"
                onClick={onClosePromptModal}
                aria-label={t('close')}
              >
                <X size={16} />
              </button>
            </div>
            {promptModal.description && (
              <p
                style={{
                  margin: '0 0 12px',
                  fontSize: 13,
                  color: 'var(--text-secondary)',
                  lineHeight: 1.45,
                }}
              >
                {promptModal.description}
              </p>
            )}
            <input
              className="field-input"
              type={promptModal.inputType ?? 'text'}
              value={promptInputValue}
              onChange={(e) => onPromptInputChange(e.target.value)}
              placeholder={promptModal.placeholder}
              autoFocus
              style={{ width: '100%', height: 38, marginBottom: 16 }}
            />
            <div style={{ display: 'flex', justifyContent: 'flex-end', gap: 8 }}>
              <button
                type="button"
                className="btn-ghost"
                onClick={onClosePromptModal}
              >
                {t('cancel')}
              </button>
              <button
                type="submit"
                className="btn-primary"
                disabled={!promptModal.allowEmpty && !promptInputValue.trim()}
              >
                {promptModal.confirmLabel ?? (locale === 'en' ? 'OK' : 'Готово')}
              </button>
            </div>
          </form>
        </div>
      )}

      {confirmDeleteChat && (
        <div className="modal-backdrop" onClick={onCloseConfirmDeleteChat}>
          <div
            className="modal-card"
            style={{ maxWidth: 420 }}
            onClick={(e) => e.stopPropagation()}
          >
            <div className="modal-head">
              <h2 className="modal-title">
                {locale === 'en' ? 'Delete chat?' : 'Удалить чат?'}
              </h2>
              <button
                type="button"
                className="icon-btn"
                onClick={onCloseConfirmDeleteChat}
                aria-label={t('close')}
              >
                <X size={16} />
              </button>
            </div>
            <p
              style={{
                margin: '0 0 18px',
                fontSize: 13.5,
                color: 'var(--text-secondary)',
                lineHeight: 1.5,
              }}
            >
              {locale === 'en'
                ? `Are you sure you want to delete the chat "${confirmDeleteChat.localAlias || confirmDeleteChat.title || privacyMeta[confirmDeleteChat.chatType].title}" with ${confirmDeleteChat.peerName}? Local message history for this chat will be permanently removed.`
                : `Вы уверены, что хотите удалить чат «${confirmDeleteChat.localAlias || confirmDeleteChat.title || privacyMeta[confirmDeleteChat.chatType].title}» с ${confirmDeleteChat.peerName}? Локальная история сообщений этого чата будет удалена без возможности восстановления.`}
            </p>
            <div style={{ display: 'flex', justifyContent: 'flex-end', gap: 8 }}>
              <button
                type="button"
                className="btn-ghost"
                onClick={onCloseConfirmDeleteChat}
              >
                {t('cancel')}
              </button>
              <button
                type="button"
                className="btn-danger"
                onClick={() => {
                  const target = confirmDeleteChat;
                  onCloseConfirmDeleteChat();
                  onConfirmDeleteDmChat(target);
                }}
              >
                {locale === 'en' ? 'Delete chat' : 'Удалить чат'}
              </button>
            </div>
          </div>
        </div>
      )}

      {incomingCallInvite && (
        <div className="incoming-call-banner" role="alert">
          <div>
            <div style={{ fontSize: 13, fontWeight: 600, color: 'var(--text-strong)' }}>
              {incomingCallInvite.callType === 'guild' || incomingCallInvite.guildId
                ? locale === 'en'
                  ? 'Voice channel invite'
                  : 'Приглашение в голосовой канал'
                : locale === 'en'
                  ? 'Incoming call'
                  : 'Входящий звонок'}
            </div>
            <div style={{ fontSize: 12, color: 'var(--text-muted)', marginTop: 2 }}>
              {incomingCallInvite.senderName}
              {incomingCallInvite.roomLabel &&
              incomingCallInvite.roomLabel !== incomingCallInvite.senderName
                ? ` → ${incomingCallInvite.roomLabel}`
                : ''}
            </div>
          </div>
          <div style={{ display: 'flex', gap: 6 }}>
            <button
              type="button"
              className="btn-primary"
              style={{ height: 32, padding: '0 13px', fontSize: 12 }}
              onClick={() => onAcceptIncomingCall(incomingCallInvite)}
            >
              <Phone size={12.5} />
              <span>{locale === 'en' ? 'Accept' : 'Принять'}</span>
            </button>
            <button
              type="button"
              className="btn-danger"
              style={{ height: 32, padding: '0 11px', fontSize: 12 }}
              onClick={() => onDeclineIncomingCall(incomingCallInvite)}
              title={locale === 'en' ? 'Decline' : 'Отклонить'}
            >
              <PhoneOff size={12.5} />
            </button>
          </div>
        </div>
      )}
    </>
  );
};
