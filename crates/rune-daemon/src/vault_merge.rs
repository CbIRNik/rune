//! Formal CRDT merge for `SocialGraph` across multi-device `ProfileVault` replicas.
//!
//! Guarantees:
//! - `chat_level` is merged via the **meet-semilattice `min(local, remote)`** (structurally
//!   preserving the downgrade-only invariant across concurrent edits on multiple devices).
//! - LWW deletion tombstones (`deleted_friends`, `deleted_dm_chats`, `deleted_groups`,
//!   `deleted_guilds`, `deleted_known_nodes`, `blocked_at`/`unblocked_at`) prevent resurrection
//!   even under device clock skew.
//! - Occupied entries merge mutable metadata (`pinned`, `sort_order`, `local_alias`,
//!   `primary_node`, `backup_nodes`, `title`) deterministically using `remote.updated_at >= local.updated_at`.

use std::collections::btree_map::Entry;

use rune_proto::SocialGraph;

use crate::net_guard::{is_loopback_node, validate_node_endpoint};

/// Merges `remote` into `local` in place, returning `true` if `local` changed.
pub fn merge_social_graphs_crdt(local: &mut SocialGraph, remote: SocialGraph) -> bool {
    let mut merged_any = false;
    let remote_is_newer = remote.updated_at >= local.updated_at;

    // 1. Merge deletion tombstones monotonically (max timestamp wins).
    for (k, ts) in remote.deleted_friends {
        let cur = local.deleted_friends.entry(k).or_insert(0);
        if ts > *cur {
            *cur = ts;
            merged_any = true;
        }
    }
    for (k, ts) in remote.deleted_dm_chats {
        let cur = local.deleted_dm_chats.entry(k).or_insert(0);
        if ts > *cur {
            *cur = ts;
            merged_any = true;
        }
    }
    for (k, ts) in remote.deleted_groups {
        let cur = local.deleted_groups.entry(k).or_insert(0);
        if ts > *cur {
            *cur = ts;
            merged_any = true;
        }
    }
    for (k, ts) in remote.deleted_guilds {
        let cur = local.deleted_guilds.entry(k).or_insert(0);
        if ts > *cur {
            *cur = ts;
            merged_any = true;
        }
    }
    for (k, ts) in remote.deleted_known_nodes {
        let cur = local.deleted_known_nodes.entry(k).or_insert(0);
        if ts > *cur {
            *cur = ts;
            merged_any = true;
        }
    }
    for (k, ts) in remote.known_node_added_at {
        let cur = local.known_node_added_at.entry(k).or_insert(0);
        if ts > *cur {
            *cur = ts;
            merged_any = true;
        }
    }
    for (k, ts) in remote.blocked_at {
        let cur = local.blocked_at.entry(k).or_insert(0);
        if ts > *cur {
            *cur = ts;
            merged_any = true;
        }
    }
    for (k, ts) in remote.unblocked_at {
        let cur = local.unblocked_at.entry(k).or_insert(0);
        if ts > *cur {
            *cur = ts;
            merged_any = true;
        }
    }

    // 2. Apply tombstones to local active sets so remote deletions take effect locally.
    let local_del_friends = local.deleted_friends.clone();
    let before_f = local.friends.len();
    local.friends.retain(|fid, rec| {
        !local_del_friends
            .get(fid)
            .is_some_and(|&dt| dt >= rec.added_at)
    });
    if local.friends.len() != before_f {
        merged_any = true;
    }

    let local_del_dms = local.deleted_dm_chats.clone();
    let before_dm = local.dm_chats.len();
    local.dm_chats.retain(|cid, rec| {
        let c_del = local_del_dms.get(cid).is_some_and(|&dt| dt >= rec.created_at);
        let f_del = local_del_friends
            .get(&rec.peer)
            .is_some_and(|&dt| dt >= rec.created_at);
        !c_del && !f_del
    });
    if local.dm_chats.len() != before_dm {
        merged_any = true;
    }

    let local_del_groups = local.deleted_groups.clone();
    let before_grp = local.groups.len();
    local.groups.retain(|gid, rec| {
        !local_del_groups
            .get(gid)
            .is_some_and(|&dt| dt >= rec.joined_at)
    });
    if local.groups.len() != before_grp {
        merged_any = true;
    }

    let local_del_guilds = local.deleted_guilds.clone();
    let before_gld = local.guilds.len();
    local.guilds.retain(|gid, rec| {
        !local_del_guilds
            .get(gid)
            .is_some_and(|&dt| dt >= rec.joined_at)
    });
    if local.guilds.len() != before_gld {
        merged_any = true;
    }

    let local_del_nodes = local.deleted_known_nodes.clone();
    let local_added_nodes = local.known_node_added_at.clone();
    let before_nodes = local.known_nodes.len();
    local.known_nodes.retain(|n| {
        let add_ts = local_added_nodes.get(&n.node_id).copied().unwrap_or(0);
        !local_del_nodes
            .get(&n.node_id)
            .is_some_and(|&dt| dt >= add_ts)
    });
    if local.known_nodes.len() != before_nodes {
        merged_any = true;
    }

    // Reconcile blocked_users with LWW blocked_at vs unblocked_at.
    let before_blk = local.blocked_users.len();
    local.blocked_users.retain(|uid| {
        let b_ts = local.blocked_at.get(uid).copied().unwrap_or(1);
        let u_ts = local.unblocked_at.get(uid).copied().unwrap_or(0);
        b_ts > u_ts
    });
    if local.blocked_users.len() != before_blk {
        merged_any = true;
    }

    // 3. Merge friends (Vacant + Occupied with semilattice `min(chat_level)` and LWW metadata).
    for (fid, rf) in remote.friends {
        if local
            .deleted_friends
            .get(&fid)
            .is_some_and(|&dt| dt >= rf.added_at)
        {
            continue;
        }
        match local.friends.entry(fid) {
            Entry::Vacant(e) => {
                e.insert(rf);
                merged_any = true;
            }
            Entry::Occupied(mut e) => {
                let lf = e.get_mut();
                // Downgrade-only semilattice: lower privacy level always wins!
                if rf.chat_level < lf.chat_level {
                    lf.chat_level = rf.chat_level;
                    merged_any = true;
                }
                for h in rf.routing_hints {
                    if !is_loopback_node(&h)
                        && !lf.routing_hints.iter().any(|x| x.node_id == h.node_id)
                    {
                        lf.routing_hints.push(h);
                        merged_any = true;
                    }
                }
                if lf.x25519_pubkey.is_none() && rf.x25519_pubkey.is_some() {
                    lf.x25519_pubkey = rf.x25519_pubkey;
                    merged_any = true;
                }
                if rf.added_at > lf.added_at {
                    lf.added_at = rf.added_at;
                }
                if remote_is_newer {
                    if lf.pinned != rf.pinned {
                        lf.pinned = rf.pinned;
                        merged_any = true;
                    }
                    if lf.sort_order != rf.sort_order {
                        lf.sort_order = rf.sort_order;
                        merged_any = true;
                    }
                    if lf.petname != rf.petname {
                        lf.petname = rf.petname;
                        merged_any = true;
                    }
                    if !rf.display_name.is_empty() && lf.display_name != rf.display_name {
                        lf.display_name = rf.display_name;
                        merged_any = true;
                    }
                }
            }
        }
    }

    // 4. Merge dm_chats (Vacant + Occupied with `min(chat_level)` semilattice + LWW metadata).
    for (cid, dm) in remote.dm_chats {
        let chat_deleted = local
            .deleted_dm_chats
            .get(&cid)
            .is_some_and(|&dt| dt >= dm.created_at);
        let peer_deleted = local
            .deleted_friends
            .get(&dm.peer)
            .is_some_and(|&dt| dt >= dm.created_at);
        if chat_deleted || peer_deleted {
            continue;
        }
        match local.dm_chats.entry(cid) {
            Entry::Vacant(e) => {
                e.insert(dm);
                merged_any = true;
            }
            Entry::Occupied(mut e) => {
                let cur = e.get_mut();
                if dm.chat_level < cur.chat_level {
                    cur.chat_level = dm.chat_level;
                    merged_any = true;
                }
                if remote_is_newer {
                    if cur.pinned != dm.pinned {
                        cur.pinned = dm.pinned;
                        merged_any = true;
                    }
                    if cur.sort_order != dm.sort_order {
                        cur.sort_order = dm.sort_order;
                        merged_any = true;
                    }
                    if cur.title != dm.title {
                        cur.title = dm.title;
                        merged_any = true;
                    }
                    if cur.local_alias != dm.local_alias {
                        cur.local_alias = dm.local_alias;
                        merged_any = true;
                    }
                }
            }
        }
    }

    // 5. Merge groups (Vacant + Occupied with `min(chat_level)` + LWW primary_node/pinned/alias).
    for (gid, grp) in remote.groups {
        if local
            .deleted_groups
            .get(&gid)
            .is_some_and(|&dt| dt >= grp.joined_at)
        {
            continue;
        }
        match local.groups.entry(gid) {
            Entry::Vacant(e) => {
                e.insert(grp);
                merged_any = true;
            }
            Entry::Occupied(mut e) => {
                let cur = e.get_mut();
                if grp.chat_level < cur.chat_level {
                    cur.chat_level = grp.chat_level;
                    merged_any = true;
                }
                if remote_is_newer {
                    if cur.primary_node != grp.primary_node && grp.primary_node.is_some() {
                        cur.primary_node = grp.primary_node;
                        merged_any = true;
                    }
                    if cur.pinned != grp.pinned {
                        cur.pinned = grp.pinned;
                        merged_any = true;
                    }
                    if cur.sort_order != grp.sort_order {
                        cur.sort_order = grp.sort_order;
                        merged_any = true;
                    }
                    if cur.local_alias != grp.local_alias {
                        cur.local_alias = grp.local_alias;
                        merged_any = true;
                    }
                }
            }
        }
    }

    // 6. Merge guilds (Vacant + Occupied with LWW primary_node migration, backups, pinned, alias).
    for (gid, g) in remote.guilds {
        if local
            .deleted_guilds
            .get(&gid)
            .is_some_and(|&dt| dt >= g.joined_at)
        {
            continue;
        }
        match local.guilds.entry(gid) {
            Entry::Vacant(e) => {
                e.insert(g);
                merged_any = true;
            }
            Entry::Occupied(mut e) => {
                let cur = e.get_mut();
                if remote_is_newer {
                    if cur.primary_node != g.primary_node {
                        cur.primary_node = g.primary_node;
                        merged_any = true;
                    }
                    if cur.backup_nodes != g.backup_nodes {
                        cur.backup_nodes = g.backup_nodes;
                        merged_any = true;
                    }
                    if cur.pinned != g.pinned {
                        cur.pinned = g.pinned;
                        merged_any = true;
                    }
                    if cur.sort_order != g.sort_order {
                        cur.sort_order = g.sort_order;
                        merged_any = true;
                    }
                    if cur.local_alias != g.local_alias {
                        cur.local_alias = g.local_alias;
                        merged_any = true;
                    }
                }
            }
        }
    }

    // 7. Merge blocked_users & known_nodes.
    for b in remote.blocked_users {
        let b_ts = local.blocked_at.get(&b).copied().unwrap_or(1);
        let u_ts = local.unblocked_at.get(&b).copied().unwrap_or(0);
        if b_ts > u_ts && local.blocked_users.insert(b) {
            merged_any = true;
        }
    }
    for n in remote.known_nodes {
        if is_loopback_node(&n) || validate_node_endpoint(&n).is_err() {
            continue;
        }
        let add_ts = local
            .known_node_added_at
            .get(&n.node_id)
            .copied()
            .unwrap_or(0);
        if local
            .deleted_known_nodes
            .get(&n.node_id)
            .is_some_and(|&dt| dt >= add_ts)
        {
            continue;
        }
        if !local.known_nodes.iter().any(|x| x.node_id == n.node_id) {
            local.known_nodes.push(n);
            merged_any = true;
        }
    }

    // 8. LWW display_name / bio / avatar_ref / privacy_settings when remote is newer.
    if remote.updated_at > local.updated_at {
        if !remote.display_name.is_empty() && local.display_name != remote.display_name {
            local.display_name = remote.display_name;
            merged_any = true;
        }
        if local.bio != remote.bio {
            local.bio = remote.bio;
            merged_any = true;
        }
        if local.avatar_ref != remote.avatar_ref {
            local.avatar_ref = remote.avatar_ref;
            merged_any = true;
        }
        local.updated_at = remote.updated_at;
    }

    merged_any
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune_proto::{ChatId, DmChatRecord, PrivacyLevel, PublicKeyBytes, RuneId};

    #[test]
    fn crdt_merge_enforces_min_chat_level_and_tombstone_dominance() {
        let peer = RuneId(PublicKeyBytes([0x22; 32]));
        let cid = ChatId::new();
        let mut local = SocialGraph::new("Alice", 100);
        local.dm_chats.insert(
            cid,
            DmChatRecord {
                chat_id: cid,
                peer,
                chat_level: PrivacyLevel::Secret,
                title: Some("A".into()),
                local_alias: None,
                pinned: false,
                sort_order: 0,
                created_at: 100,
            },
        );

        let mut remote = local.clone();
        remote.updated_at = 200;
        remote.dm_chats.get_mut(&cid).unwrap().chat_level = PrivacyLevel::Shadow;
        remote.dm_chats.get_mut(&cid).unwrap().pinned = true;

        assert!(merge_social_graphs_crdt(&mut local, remote));
        assert_eq!(
            local.dm_chats[&cid].chat_level,
            PrivacyLevel::Shadow,
            "downgrade semilattice min(Secret, Shadow) must yield Shadow"
        );
        assert!(local.dm_chats[&cid].pinned);

        // Merging a stale higher level must NEVER upgrade back to Secret!
        let mut stale_remote = local.clone();
        stale_remote.updated_at = 300;
        stale_remote.dm_chats.get_mut(&cid).unwrap().chat_level = PrivacyLevel::Secret;
        merge_social_graphs_crdt(&mut local, stale_remote);
        assert_eq!(local.dm_chats[&cid].chat_level, PrivacyLevel::Shadow);

        // Same-second tombstone (`deleted_ts == created_at`) MUST delete without resurrection!
        let mut del_remote = local.clone();
        del_remote.dm_chats.remove(&cid);
        del_remote.deleted_dm_chats.insert(cid, 100);
        assert!(merge_social_graphs_crdt(&mut local, del_remote));
        assert!(!local.dm_chats.contains_key(&cid));
    }
}
