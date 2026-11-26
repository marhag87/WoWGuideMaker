//! Professions, for profession quests (Camping 101 needs the profession learned) and for
//! routing to trainers.

use serde::Deserialize;
use serde::Serialize;

use crate::ids::SkillId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Profession {
    Alchemy,
    Blacksmithing,
    Enchanting,
    Engineering,
    Herbalism,
    Leatherworking,
    Mining,
    Skinning,
    Tailoring,
    Cooking,
    FirstAid,
    Fishing,
}

impl Profession {
    pub const ALL: [Self; 12] = [
        Self::Alchemy,
        Self::Blacksmithing,
        Self::Enchanting,
        Self::Engineering,
        Self::Herbalism,
        Self::Leatherworking,
        Self::Mining,
        Self::Skinning,
        Self::Tailoring,
        Self::Cooking,
        Self::FirstAid,
        Self::Fishing,
    ];

    /// The skill line id, as in quest skill requirements.
    pub const fn skill(self) -> SkillId {
        SkillId(match self {
            Self::Alchemy => 171,
            Self::Blacksmithing => 164,
            Self::Enchanting => 333,
            Self::Engineering => 202,
            Self::Herbalism => 182,
            Self::Leatherworking => 165,
            Self::Mining => 186,
            Self::Skinning => 393,
            Self::Tailoring => 197,
            Self::Cooking => 185,
            Self::FirstAid => 129,
            Self::Fishing => 356,
        })
    }

    pub fn from_skill(skill: SkillId) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|profession| profession.skill() == skill)
    }

    /// The name as the game writes it ("First Aid").
    pub const fn name(self) -> &'static str {
        match self {
            Self::Alchemy => "Alchemy",
            Self::Blacksmithing => "Blacksmithing",
            Self::Enchanting => "Enchanting",
            Self::Engineering => "Engineering",
            Self::Herbalism => "Herbalism",
            Self::Leatherworking => "Leatherworking",
            Self::Mining => "Mining",
            Self::Skinning => "Skinning",
            Self::Tailoring => "Tailoring",
            Self::Cooking => "Cooking",
            Self::FirstAid => "First Aid",
            Self::Fishing => "Fishing",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skills_round_trip() {
        for profession in Profession::ALL {
            assert_eq!(Profession::from_skill(profession.skill()), Some(profession));
        }
        assert_eq!(Profession::from_skill(SkillId(1)), None);
        assert_eq!(Profession::FirstAid.name(), "First Aid");
    }
}
