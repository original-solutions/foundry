use super::*;
use foundry_proto::settings::{DirectorResponses, ProjectNeedsInfo};

fn needs_info(word: ProjectNeedsInfo) -> DirectorResponses {
    DirectorResponses {
        needs_info: Some(word),
        ..Default::default()
    }
}

#[test]
fn two_projects_under_one_default_each_draft_by_their_own_word() {
    use ProjectNeedsInfo::{Draft, Off};
    for fleet in [NeedsInfoMode::Draft, NeedsInfoMode::Off] {
        for (mine, theirs, drafts) in [(Draft, Off, 1), (Off, Draft, 0)] {
            let mut rig = Rig::new();
            let run = ready(&mut rig);
            rig.shared.director.needs_info = fleet;
            rig.project_settings(|project| project.director_responses = needs_info(mine));
            rig.shared
                .project_factory
                .entry(other_project())
                .or_default()
                .director_responses = needs_info(theirs);

            let report = directed(&mut rig, DIRECTOR);

            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(
                record(&rig, &run).is_some(),
                drafts == 1,
                "{fleet:?} {mine:?}"
            );
            assert_eq!(sends(&rig).len(), drafts, "{fleet:?} {mine:?}");
        }
    }
}
