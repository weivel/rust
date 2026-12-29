//! Each vector's test compares the run's witness with the vector's whole `then`, and holds the sink and the log to
//! what the vector allows.

use std::sync::{Mutex, OnceLock};

use weivel_rust::conformance::{HostProgramFixtures, LayerDriver, LayerVector, LayerWitness};
use weivel_rust::core::{FailureKind, LogLevel};

use crate::support;

pub fn driver() -> &'static LayerDriver {
    static DRIVER: OnceLock<LayerDriver> = OnceLock::new();
    DRIVER.get_or_init(|| {
        let reader = support::standard_contracts_reader();
        LayerDriver::new(support::core_binary(), support::standard_json(), reader)
            .with_echo_library(support::shared_library("weivel_standard_echo"))
            .with_described_library(support::shared_library("weivel_standard_described"))
            .with_host_program(HostProgramFixtures {
                stub_host: support::stub_host_library(),
                core: support::shared_library("weivel_core"),
                standard: support::shared_library("weivel_standard"),
                plugins: support::shared_library("weivel_test_plugins"),
            })
    })
}

pub fn vectors() -> Vec<LayerVector> {
    driver()
        .read(&support::layer_vector_directory())
        .expect("the pinned kit's layer vectors read")
}

fn vector(id: &str) -> LayerVector {
    vectors()
        .into_iter()
        .find(|vector| vector.id == id)
        .unwrap_or_else(|| panic!("the pinned kit carries no layer vector {id}"))
}

/// Taken by each `library`, `description` and `host` vector for its whole run: a process maps a library once however
/// often it is opened, so two runs at once would each keep the other's binary open and read the other's unloads and
/// releases, and `stub-host` keeps one run at a time.
static ONE_LIBRARY_RUN_AT_A_TIME: Mutex<()> = Mutex::new(());

fn runs_alone(id: &str) -> bool {
    ["library/", "description/", "host/"]
        .iter()
        .any(|directory| id.starts_with(directory))
}

fn witnessed(id: &str) -> LayerWitness {
    witnessed_vector(&vector(id))
}

/// Sits `vector` and holds the witness to its whole `then`, with no error logged.
pub fn witnessed_vector(vector: &LayerVector) -> LayerWitness {
    let id = vector.id.as_str();
    let _alone = runs_alone(id).then(|| {
        ONE_LIBRARY_RUN_AT_A_TIME
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    });
    let witness = driver()
        .witness(vector)
        .unwrap_or_else(|failure| panic!("{id} could not be driven: {failure}"));
    assert_eq!(witness.observed, vector.then, "{id}");
    let errors: Vec<_> = witness
        .logs
        .iter()
        .filter(|record| record.level == LogLevel::ERROR)
        .collect();
    assert!(errors.is_empty(), "{id} logged errors: {errors:?}");
    witness
}

fn witnessed_quietly(id: &str) {
    let witness = witnessed(id);
    assert!(
        witness.failures.is_empty(),
        "{id} told the sink: {:?}",
        witness.failures
    );
}

/// The ids of every vector the suite sits, each one test of its own named after it, so the id stands alone in this
/// source as the kit's `layers` check asks.
macro_rules! layer_vectors {
    ($($test:ident => $id:literal,)*) => {
        pub const SAT: &[&str] = &[$($id),*];

        $(
            #[test]
            fn $test() {
                witnessed_quietly($id);
            }
        )*
    };
}

layer_vectors! {
    a_broken_count_description_fails_the_load => "description/a-broken-count-description-fails-the-load",
    a_checked_description_registers_the_providers_own_pointer => "description/a-checked-description-registers-the-providers-own-pointer",
    a_definition_described_without_its_nested_description_fails_the_load => "description/a-definition-described-without-its-nested-description-fails-the-load",
    a_description_of_another_revision_fails_the_load => "description/a-description-of-another-revision-fails-the-load",
    a_contracts_description_of_another_revision_fails_the_load => "description/a-contracts-description-of-another-revision-fails-the-load",
    a_library_publishing_only_contracts_loads_and_registers_nothing => "description/a-library-publishing-only-contracts-loads-and-registers-nothing",
    two_contracts_answered_by_one_table_fail_the_load => "description/two-contracts-answered-by-one-table-fail-the-load",
    a_text_the_library_does_not_export_fails_the_load => "description/a-text-the-library-does-not-export-fails-the-load",
    a_table_function_the_library_does_not_export_fails_the_load => "description/a-table-function-the-library-does-not-export-fails-the-load",
    a_declaration_of_two_faults_is_refused_at_the_first => "description/a-declaration-of-two-faults-is-refused-at-the-first",
    a_declaration_is_compared_before_its_tables => "description/a-declaration-is-compared-before-its-tables",
    a_text_is_read_before_the_release_is_looked_up => "description/a-text-is-read-before-the-release-is-looked-up",
    a_text_of_a_newer_form_fails_the_load => "description/a-text-of-a-newer-form-fails-the-load",
    a_text_cut_off_fails_the_load => "description/a-text-cut-off-fails-the-load",
    a_table_without_a_text_fails_the_load => "description/a-table-without-a-text-fails-the-load",
    a_table_of_another_size_fails_the_load => "description/a-table-of-another-size-fails-the-load",
    a_contract_the_text_lacks_fails_the_load => "description/a-contract-the-text-lacks-fails-the-load",
    a_contract_the_declaration_lacks_fails_the_load => "description/a-contract-the-declaration-lacks-fails-the-load",
    a_contract_in_another_list_fails_the_load => "description/a-contract-in-another-list-fails-the-load",
    a_blocking_operation_answers_as_any_does_and_is_reported_blocking => "description/binding/a-blocking-operation-answers-as-any-does-and-is-reported-blocking",
    a_handle_the_plugin_never_released_is_released_at_the_unload => "description/binding/a-handle-the-plugin-never-released-is-released-at-the-unload",
    a_missing_required_input_answers_malformed => "description/binding/a-missing-required-input-answers-malformed",
    a_nested_definitions_answers_are_released_exactly_once => "description/binding/a-nested-definitions-answers-are-released-exactly-once",
    a_none_answer_arrives_as_none => "description/binding/a-none-answer-arrives-as-none",
    an_unknown_outcome_is_told_apart_from_a_refusal => "description/binding/an-unknown-outcome-is-told-apart-from-a-refusal",
    a_refusal_arrives_with_its_detail_and_fix => "description/binding/a-refusal-arrives-with-its-detail-and-fix",
    an_answer_carrying_a_definition_is_callable_until_released => "description/binding/an-answer-carrying-a-definition-is-callable-until-released",
    an_input_the_operation_does_not_take_is_the_callers_mistake => "description/binding/an-input-the-operation-does-not-take-is-the-callers-mistake",
    an_operation_its_provider_does_not_offer_is_the_callers_mistake => "description/binding/an-operation-its-provider-does-not-offer-is-the-callers-mistake",
    every_answer_is_released_exactly_once => "description/binding/every-answer-is-released-exactly-once",
    find_answers_a_text_the_provider_keeps => "description/binding/find-answers-a-text-the-provider-keeps",
    grow_takes_and_answers_a_size => "description/binding/grow-takes-and-answers-a-size",
    halve_takes_and_answers_a_double => "description/binding/halve-takes-and-answers-a-double",
    invert_takes_and_answers_a_32_bit_flag_word => "description/binding/invert-takes-and-answers-a-32-bit-flag-word",
    measure_takes_bytes_and_their_length => "description/binding/measure-takes-bytes-and-their-length",
    negate_takes_and_answers_a_signed_64_bit_integer => "description/binding/negate-takes-and-answers-a-signed-64-bit-integer",
    open_answers_a_handle_and_use_takes_it => "description/binding/open-answers-a-handle-and-use-takes-it",
    outline_copies_nodes_holding_nodes_both_ways => "description/binding/outline-copies-nodes-holding-nodes-both-ways",
    reflect_answers_every_member_kind => "description/binding/reflect-answers-every-member-kind",
    swap_shade_takes_and_answers_an_enum_value => "description/binding/swap-shade-takes-and-answers-an-enum-value",
    tree_answers_a_value_tree => "description/binding/tree-answers-a-value-tree",
    visit_takes_a_handle_inside_a_struct => "description/binding/visit-takes-a-handle-inside-a-struct",
    weigh_takes_a_value_by_pointer => "description/binding/weigh-takes-a-value-by-pointer",
    a_refused_verify_quarantines_the_plugin => "consume/a-refused-verify-quarantines-the-plugin",
    a_release_deactivates_then_releases_then_forgets => "lifecycle/a-release-deactivates-then-releases-then-forgets",
    an_activate_refused_at_once_is_quarantined_before_the_next_starts => "lifecycle/an-activate-refused-at-once-is-quarantined-before-the-next-starts",
    an_activate_that_settles_at_once_is_verified_before_the_next_starts => "lifecycle/an-activate-that-settles-at-once-is-verified-before-the-next-starts",
    an_awaited_want_does_not_hold_back_a_later_plugin => "lifecycle/an-awaited-want-does-not-hold-back-a-later-plugin",
    destroy_releases_a_plugin_whose_activate_is_in_flight => "lifecycle/destroy-releases-a-plugin-whose-activate-is-in-flight",
    events_of_an_activate_wait_for_every_activate_of_the_plan => "lifecycle/events-of-an-activate-wait-for-every-activate-of-the-plan",
    a_binary_closes_once_every_definition_service_is_released => "library/a-binary-closes-once-every-definition-service-is-released",
    a_binary_stays_open_while_a_holding_lives => "library/a-binary-stays-open-while-a-holding-lives",
    a_binary_with_no_holding_closes_at_the_unload => "library/a-binary-with-no-holding-closes-at-the-unload",
    a_declaration_of_neither_a_service_nor_a_contract_fails_the_load => "library/a-declaration-of-neither-a-service-nor-a-contract-fails-the-load",
    a_definition_at_its_size_loads => "library/a-definition-at-its-size-loads",
    a_definition_below_its_size_fails_the_load => "library/a-definition-below-its-size-fails-the-load",
    a_definition_is_the_providers_own_pointer => "library/a-definition-is-the-providers-own-pointer",
    a_forgotten_holder_ends_its_late_holding => "library/a-forgotten-holder-ends-its-late-holding",
    a_held_bytes_answer_keeps_the_binary_open_past_the_last_holding => "library/a-held-bytes-answer-keeps-the-binary-open-past-the-last-holding",
    a_holding_ended_with_its_holder_closes_the_binary => "library/a-holding-ended-with-its-holder-closes-the-binary",
    a_null_definition_fails_the_load => "library/a-null-definition-fails-the-load",
    a_release_event_after_its_owner_was_quarantined_reaches_no_one => "library/a-release-event-after-its-owner-was-quarantined-reaches-no-one",
    an_owner_hears_the_release_its_own_release_queued => "library/an-owner-hears-the-release-its-own-release-queued",
    an_unload_revokes_every_holding_of_a_definition => "library/an-unload-revokes-every-holding-of-a-definition",
    a_definition_above_its_size_fails_the_load => "library/a-definition-above-its-size-fails-the-load",
    a_registration_at_the_deadline_loses => "want/a-registration-at-the-deadline-loses",
    a_registration_past_an_unfired_deadline_loses => "want/a-registration-past-an-unfired-deadline-loses",
    a_settled_want_disarms_the_timer => "want/a-settled-want-disarms-the-timer",
    a_timed_want_arms_the_timer_at_its_deadline => "want/a-timed-want-arms-the-timer-at-its-deadline",
    a_library_declaring_a_standard_id_makes_the_scope_unofferable => "host/a-library-declaring-a-standard-id-makes-the-scope-unofferable",
    a_malformed_next_ends_the_run => "host/a-malformed-next-ends-the-run",
    a_malformed_plan_loads_none_of_its_libraries => "host/a-malformed-plan-loads-none-of-its-libraries",
    a_method_of_a_service_no_plugin_registered_reaches_finished_as_a_failure => "host/a-method-of-a-service-no-plugin-registered-reaches-finished-as-a-failure",
    a_method_run_whose_plugin_was_not_activated_reaches_finished_as_a_failure => "host/a-method-run-whose-plugin-was-not-activated-reaches-finished-as-a-failure",
    a_method_the_service_does_not_offer_reaches_finished_as_a_failure => "host/a-method-the-service-does-not-offer-reaches-finished-as-a-failure",
    a_plan_library_that_will_not_load_still_stops => "host/a-plan-library-that-will-not-load-still-stops",
    a_plan_naming_a_method_without_a_service_is_malformed => "host/a-plan-naming-a-method-without-a-service-is-malformed",
    a_plan_naming_a_service_without_a_method_is_malformed => "host/a-plan-naming-a-service-without-a-method-is-malformed",
    a_plan_naming_an_empty_service_is_malformed => "host/a-plan-naming-an-empty-service-is-malformed",
    a_plugin_is_offered_no_scope_or_host_service => "host/a-plugin-is-offered-no-scope-or-host-service",
    a_plugin_reads_its_own_scoped_config => "host/a-plugin-reads-its-own-scoped-config",
    a_plugin_without_a_scope_is_offered_nothing => "host/a-plugin-without-a-scope-is-offered-nothing",
    a_refused_scope_quarantines_that_plugin_alone => "host/a-refused-scope-quarantines-that-plugin-alone",
    a_refused_start_calls_nothing_else => "host/a-refused-start-calls-nothing-else",
    a_refused_started_still_stops => "host/a-refused-started-still-stops",
    a_refused_tick_still_stops => "host/a-refused-tick-still-stops",
    a_service_another_plugin_provides_reaches_finished_as_a_failure => "host/a-service-another-plugin-provides-reaches-finished-as-a-failure",
    a_stop_request_during_activation_waits_for_started => "host/a-stop-request-during-activation-waits-for-started",
    a_stop_request_during_an_action_waits_for_finished => "host/a-stop-request-during-an-action-waits-for-finished",
    a_stop_request_stops_cleanly_while_a_tick_waits => "host/a-stop-request-stops-cleanly-while-a-tick-waits",
    a_throwing_action_reaches_finished_as_a_failure => "host/a-throwing-action-reaches-finished-as-a-failure",
    a_throwing_method_reaches_finished_as_a_failure => "host/a-throwing-method-reaches-finished-as-a-failure",
    an_action_answering_nothing_reaches_finished_as_none => "host/an-action-answering-nothing-reaches-finished-as-none",
    an_action_calls_a_method_of_a_service_its_plugin_provides => "host/an-action-calls-a-method-of-a-service-its-plugin-provides",
    an_action_named_alone_runs_the_entrys_action_beside_a_provided_service => "host/an-action-named-alone-runs-the-entrys-action-beside-a-provided-service",
    an_action_runs_and_its_result_reaches_finished => "host/an-action-runs-and-its-result-reaches-finished",
    an_activation_that_throws_is_told_as_failed => "host/an-activation-that-throws-is-told-as-failed",
    an_unreadable_manifest_is_refused_and_the_rest_activate => "host/an-unreadable-manifest-is-refused-and-the-rest-activate",
    start_hands_its_arguments_and_activates_the_plan_in_order => "host/start-hands-its-arguments-and-activates-the-plan-in-order",
    stop_answers_the_exit_code => "host/stop-answers-the-exit-code",
    tick_is_called_at_each_time_it_answered => "host/tick-is-called-at-each-time-it-answered",
    a_library_declaring_a_scope_service_id_makes_the_scope_unofferable => "host/a-library-declaring-a-scope-service-id-makes-the-scope-unofferable",
    a_null_scope_service_list_beside_a_count_refuses_its_plugin => "host/a-null-scope-service-list-beside-a-count-refuses-its-plugin",
    a_plugin_given_no_scope_service_cannot_resolve_it => "host/a-plugin-given-no-scope-service-cannot-resolve-it",
    a_refused_scope_withdraws_the_services_it_already_offered => "host/a-refused-scope-withdraws-the-services-it-already-offered",
    a_scope_leaving_its_list_empty_offers_the_four_alone => "host/a-scope-leaving-its-list-empty-offers-the-four-alone",
    a_scope_service_answers_its_own_plugin_after_another_scope_opened => "host/a-scope-service-answers-its-own-plugin-after-another-scope-opened",
    a_scope_service_answers_its_plugins_name => "host/a-scope-service-answers-its-plugins-name",
    a_scope_service_id_given_twice_refuses_its_plugin => "host/a-scope-service-id-given-twice-refuses-its-plugin",
    a_scope_service_under_a_null_id_refuses_its_plugin => "host/a-scope-service-under-a-null-id-refuses-its-plugin",
    a_scope_service_under_a_standard_id_refuses_its_plugin => "host/a-scope-service-under-a-standard-id-refuses-its-plugin",
    a_scope_service_under_a_withheld_standard_id_refuses_its_plugin => "host/a-scope-service-under-a-withheld-standard-id-refuses-its-plugin",
    a_scope_service_under_an_empty_id_refuses_its_plugin => "host/a-scope-service-under-an-empty-id-refuses-its-plugin",
    a_scope_service_under_an_id_another_plugin_provides_refuses_its_plugin => "host/a-scope-service-under-an-id-another-plugin-provides-refuses-its-plugin",
    a_scope_service_whose_description_breaks_only_a_convention_refuses_its_plugin => "host/a-scope-service-whose-description-breaks-only-a-convention-refuses-its-plugin",
    a_scope_service_whose_description_fails_the_check_refuses_its_plugin => "host/a-scope-service-whose-description-fails-the-check-refuses-its-plugin",
    a_scope_service_with_a_null_definition_refuses_its_plugin => "host/a-scope-service-with-a-null-definition-refuses-its-plugin",
    a_scope_service_without_a_description_refuses_its_plugin => "host/a-scope-service-without-a-description-refuses-its-plugin",
    two_plugins_given_one_id_each_hear_their_own_name => "host/two-plugins-given-one-id-each-hear-their-own-name",
    a_cancel_reaches_a_blocking_call_in_flight => "host/wire/a-cancel-reaches-a-blocking-call-in-flight",
    a_dropped_connection_cancels_the_wait_it_serves => "host/wire/a-dropped-connection-cancels-the-wait-it-serves",
    a_dropped_connection_releases_its_handles => "host/wire/a-dropped-connection-releases-its-handles",
    a_mirror_provider_answers => "host/wire/a-mirror-provider-answers",
    a_stream_is_read_to_its_end => "host/wire/a-stream-is-read-to-its-end",
    a_wrong_secret_imports_nothing => "host/wire/a-wrong-secret-imports-nothing",
    the_provider_closing_fails_a_pending_call_and_withdraws_the_mirror => "host/wire/the-provider-closing-fails-a-pending-call-and-withdraws-the-mirror",
    a_capability_no_loaded_library_publishes_is_provided_unchecked => "host/contract/a-capability-no-loaded-library-publishes-is-provided-unchecked",
    an_implementation_lacking_next_is_refused_at_provide => "host/contract/an-implementation-lacking-next-is-refused-at-provide",
    an_implementation_missing_an_operation_is_refused_at_provide => "host/contract/an-implementation-missing-an-operation-is-refused-at-provide",
    an_implementation_lacking_only_an_appended_operation_is_accepted => "host/contract/an-implementation-lacking-only-an-appended-operation-is-accepted",
    an_implementation_offering_every_operation_is_accepted => "host/contract/an-implementation-offering-every-operation-is-accepted",
    an_implementation_offering_more_than_the_contract_is_accepted => "host/contract/an-implementation-offering-more-than-the-contract-is-accepted",
    the_first_missing_operation_the_description_lists_is_named => "host/contract/the-first-missing-operation-the-description-lists-is-named",
    a_plugin_built_with_a_contract_nobody_offers_is_refused => "host/supports/a-plugin-built-with-a-contract-nobody-offers-is-refused",
    a_plugin_built_with_a_later_revision_of_its_language_is_refused => "host/supports/a-plugin-built-with-a-later-revision-of-its-language-is-refused",
    a_plugin_built_with_the_revisions_offered_activates => "host/supports/a-plugin-built-with-the-revisions-offered-activates",
    a_plugin_needing_a_later_revision_of_a_scope_service_is_refused => "host/supports/a-plugin-needing-a-later-revision-of-a-scope-service-is-refused",
    a_plugin_needing_a_later_revision_of_its_further_service_is_refused => "host/supports/a-plugin-needing-a-later-revision-of-its-further-service-is-refused",
    an_optional_service_at_an_earlier_revision_is_absent => "host/supports/an-optional-service-at-an-earlier-revision-is-absent",
    an_optional_service_nobody_offers_is_absent => "host/supports/an-optional-service-nobody-offers-is-absent",
    a_plugin_needing_a_host_only_service_is_refused => "host/supports/a-plugin-needing-a-host-only-service-is-refused",
    a_host_only_service_is_absent_for_a_plugin_wishing_for_it => "host/supports/a-host-only-service-is-absent-for-a-plugin-wishing-for-it",
    a_host_only_service_loads_after_a_library_serving_plugins_its_id => "host/supports/a-host-only-service-loads-after-a-library-serving-plugins-its-id",
    a_host_only_service_loads_before_a_library_serving_plugins_its_id => "host/supports/a-host-only-service-loads-before-a-library-serving-plugins-its-id",
    a_plugin_before_a_provider_that_lacks_its_own_need_is_refused => "host/supports/a-plugin-before-a-provider-that-lacks-its-own-need-is-refused",
    a_plugin_after_a_provider_that_lacks_its_own_need_is_refused => "host/supports/a-plugin-after-a-provider-that-lacks-its-own-need-is-refused",
    a_plugin_listed_twice_still_provides_what_another_needs => "host/supports/a-plugin-listed-twice-still-provides-what-another-needs",
    a_scope_service_under_an_id_a_later_plugin_provides_refuses_its_plugin => "host/a-scope-service-under-an-id-a-later-plugin-provides-refuses-its-plugin",
    a_plugin_providing_a_foreign_id_is_refused_and_costs_no_other_its_scope => "host/a-plugin-providing-a-foreign-id-is-refused-and-costs-no-other-its-scope",
    a_plugin_needing_a_service_nobody_offers_is_refused => "host/supports/a-plugin-needing-a-service-nobody-offers-is-refused",
    a_plugin_needing_a_service_offered_only_under_its_next_contract_is_refused => "host/supports/a-plugin-needing-a-service-offered-only-under-its-next-contract-is-refused",
    a_plugin_needing_a_service_a_later_plugin_provides_activates => "host/supports/a-plugin-needing-a-service-a-later-plugin-provides-activates",
    a_plugin_needing_a_later_revision_of_another_plugins_service_is_refused => "host/supports/a-plugin-needing-a-later-revision-of-another-plugins-service-is-refused",
    a_plugin_needing_a_service_of_a_refused_plugin_is_refused => "host/supports/a-plugin-needing-a-service-of-a-refused-plugin-is-refused",
    a_plugin_needing_a_later_revision_of_a_librarys_service_is_refused => "host/supports/a-plugin-needing-a-later-revision-of-a-librarys-service-is-refused",
    a_plugin_needing_a_later_revision_of_its_events_is_refused => "host/supports/a-plugin-needing-a-later-revision-of-its-events-is-refused",
    a_plugin_wishing_for_a_later_revision_of_a_librarys_service_runs_without_it => "host/supports/a-plugin-wishing-for-a-later-revision-of-a-librarys-service-runs-without-it",
    a_plugin_wishing_for_a_later_revision_of_its_events_runs_without_them => "host/supports/a-plugin-wishing-for-a-later-revision-of-its-events-runs-without-them",
    a_scope_service_stating_no_revision_refuses_the_plugin => "host/supports/a-scope-service-stating-no-revision-refuses-the-plugin",
    a_full_queue_drops_its_oldest_and_the_next_event_counts_them => "host/events/a-full-queue-drops-its-oldest-and-the-next-event-counts-them",
    a_library_declaring_weivel_events_is_withheld_and_the_bus_answers => "host/events/a-library-declaring-weivel-events-is-withheld-and-the-bus-answers",
    a_payload_is_heard_as_json => "host/events/a-payload-is-heard-as-json",
    a_plugin_declaring_no_events_is_offered_none => "host/events/a-plugin-declaring-no-events-is-offered-none",
    a_plugin_whose_activation_fails_hears_nothing => "host/events/a-plugin-whose-activation-fails-hears-nothing",
    a_released_subscription_hears_nothing_more => "host/events/a-released-subscription-hears-nothing-more",
    a_scope_answering_weivel_events_refuses_its_plugin => "host/events/a-scope-answering-weivel-events-refuses-its-plugin",
    a_subscriber_activated_after_the_publish_hears_nothing => "host/events/a-subscriber-activated-after-the-publish-hears-nothing",
    an_action_is_followed_by_one_delivery => "host/events/an-action-is-followed-by-one-delivery",
    an_event_a_listener_publishes_is_heard_on_a_later_delivery => "host/events/an-event-a-listener-publishes-is-heard-on-a-later-delivery",
    an_event_an_action_publishes_is_heard_before_finished => "host/events/an-event-an-action-publishes-is-heard-before-finished",
    an_event_is_heard_once_the_activation_that_published_it_ended => "host/events/an-event-is-heard-once-the-activation-that-published-it-ended",
    an_event_reaches_a_subscriber_with_its_publisher => "host/events/an-event-reaches-a-subscriber-with-its-publisher",
    an_undeclared_publish_and_subscribe_are_refused_and_the_run_goes_on => "host/events/an-undeclared-publish-and-subscribe-are-refused-and-the-run-goes-on",
    listeners_publishing_to_each_other_do_not_hold_back_a_tick => "host/events/listeners-publishing-to-each-other-do-not-hold-back-a-tick",
    one_publishers_events_are_heard_in_the_order_published => "host/events/one-publishers-events-are-heard-in-the-order-published",
}

/// Its one listener panics on every call, which is a plugin callback's failure told to the sink, and nothing else.
#[test]
fn a_throwing_listener_does_not_silence_the_others() {
    let id = "consume/a-throwing-listener-does-not-silence-the-others";
    let witness = witnessed(id);
    let told: Vec<(FailureKind, bool)> = witness
        .failures
        .iter()
        .map(|failure| {
            (
                failure.kind,
                failure
                    .text
                    .contains("the throwing listener of screens was handed calendar provide"),
            )
        })
        .collect();
    assert_eq!(told, vec![(FailureKind::PluginCallback, true)]);
}

pub const SAT_WITH_ITS_OWN_TEST: &[&str] =
    &["consume/a-throwing-listener-does-not-silence-the-others"];
