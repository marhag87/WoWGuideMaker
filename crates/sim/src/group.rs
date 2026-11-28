//! Who is leveling: the characters of a group, the main first. Solo is a group of one. See
//! `docs/groups.md`.

use std::collections::BTreeSet;
use std::ops::Deref;

use model::Class;
use model::Faction;
use model::Profession;
use model::Race;
use serde::Deserialize;
use serde::Serialize;
use travel::FlightAccess;

/// One character of a group.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Member {
    pub race: Race,
    pub class: Class,
    pub flights: FlightAccess,
    pub start_level: u8,
    /// Starting rested XP pool.
    #[serde(default)]
    pub rested: u32,
    /// Professions this character will learn: the route visits their trainers, and their
    /// profession quests become available once learned.
    #[serde(default)]
    pub professions: BTreeSet<Profession>,
    /// Professions whose skill-up materials the player already has (an alt, the bank): those
    /// material objectives are done on accept.
    #[serde(default)]
    pub materials_on_hand: BTreeSet<Profession>,
}

/// The characters leveling together, the main first: the one played from. Never empty, and all
/// of one faction. Stored as a list.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "Vec<Member>", into = "Vec<Member>")]
pub struct Members(Vec<Member>);

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum MembersError {
    #[error("a group needs at least one character")]
    Empty,
    #[error("a group's characters must all be of one faction")]
    MixedFactions,
}

impl Members {
    /// A group of one.
    pub fn solo(member: Member) -> Self {
        Self(vec![member])
    }

    /// `count` copies of one character (at least one).
    pub fn copies(member: Member, count: u8) -> Self {
        Self(vec![member; usize::from(count.max(1))])
    }

    pub fn new(members: Vec<Member>) -> Result<Self, MembersError> {
        let first = members.first().ok_or(MembersError::Empty)?;
        let faction = first.race.faction();
        if members
            .iter()
            .any(|member| member.race.faction() != faction)
        {
            return Err(MembersError::MixedFactions);
        }
        Ok(Self(members))
    }

    /// The main character: the one played from.
    pub fn main(&self) -> &Member {
        &self.0[0]
    }

    pub fn faction(&self) -> Faction {
        self.main().race.faction()
    }
}

impl Deref for Members {
    type Target = [Member];

    fn deref(&self) -> &[Member] {
        &self.0
    }
}

impl TryFrom<Vec<Member>> for Members {
    type Error = MembersError;

    fn try_from(members: Vec<Member>) -> Result<Self, MembersError> {
        Self::new(members)
    }
}

impl From<Members> for Vec<Member> {
    fn from(members: Members) -> Self {
        members.0
    }
}

#[cfg(test)]
mod tests {
    use testresult::TestResult;

    use super::*;

    fn member(race: Race) -> Member {
        Member {
            race,
            class: Class::Warrior,
            flights: FlightAccess::All,
            start_level: 1,
            rested: 0,
            professions: BTreeSet::new(),
            materials_on_hand: BTreeSet::new(),
        }
    }

    #[test]
    fn a_group_is_never_empty_and_of_one_faction() -> TestResult {
        assert_eq!(Members::new(Vec::new()), Err(MembersError::Empty));
        assert_eq!(
            Members::new(vec![member(Race::Tauren), member(Race::Human)]),
            Err(MembersError::MixedFactions)
        );
        let pair = Members::new(vec![member(Race::Tauren), member(Race::Orc)])?;
        assert_eq!(pair.len(), 2);
        assert_eq!(pair.main().race, Race::Tauren);
        assert_eq!(Members::copies(member(Race::Orc), 0).len(), 1);
        Ok(())
    }

    #[test]
    fn reads_and_writes_as_a_list() -> TestResult {
        let pair = Members::new(vec![member(Race::Tauren), member(Race::Orc)])?;
        let text = ron::to_string(&pair)?;
        assert!(text.starts_with('['), "{text}");
        assert_eq!(ron::from_str::<Members>(&text)?, pair);
        assert!(ron::from_str::<Members>("[]").is_err());
        Ok(())
    }
}
