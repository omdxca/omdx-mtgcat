// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

import Foundation

struct VoteConfig {
    var votesToPrint: UInt32 = 3
    var correctionMargin: UInt32 = 2
    var fastVotes: UInt32 = 2
}

enum VoteEvent: Equatable {
    case card(id: CardIdentity, votes: UInt32)
    case corrected(id: CardIdentity, previous: String, votes: UInt32, previousVotes: UInt32)
}

/// Voting over confident reads of one physical card. Port of `src/vote.rs`.
final class Voter {
    var cfg: VoteConfig
    private var tallies: [(CardIdentity, UInt32)] = []
    private var strong: [(String, UInt32)] = []
    private var emitted: String?

    init(cfg: VoteConfig = VoteConfig()) { self.cfg = cfg }

    func reset() {
        tallies.removeAll()
        strong.removeAll()
        emitted = nil
    }

    func leader() -> (String, UInt32)? {
        tallies.first.map { ($0.0.name, $0.1) }
    }

    func observe(_ id: CardIdentity, strong isStrong: Bool) -> VoteEvent? {
        if isStrong {
            if let i = strong.firstIndex(where: { $0.0 == id.name }) {
                strong[i].1 += 1
            } else {
                strong.append((id.name, 1))
            }
        }
        if let i = tallies.firstIndex(where: { $0.0.name == id.name }) {
            tallies[i].1 += 1
        } else {
            tallies.append((id, 1))
        }
        tallies.sort { $0.1 > $1.1 }
        let leader = tallies[0]
        let second = tallies.count > 1 ? tallies[1].1 : 0
        if emitted == nil {
            let strongCount = strong.first(where: { $0.0 == leader.0.name })?.1 ?? 0
            let fast = cfg.fastVotes > 0 && strongCount >= cfg.fastVotes && second == 0
            if (leader.1 >= cfg.votesToPrint && leader.1 > second) || fast {
                emitted = leader.0.name
                return .card(id: leader.0, votes: leader.1)
            }
        } else if let prev = emitted, prev != leader.0.name {
            let pv = tallies.first(where: { $0.0.name == prev })?.1 ?? 0
            if leader.1 >= cfg.votesToPrint && leader.1 >= pv + cfg.correctionMargin {
                emitted = leader.0.name
                return .corrected(id: leader.0, previous: prev, votes: leader.1, previousVotes: pv)
            }
        }
        return nil
    }
}
