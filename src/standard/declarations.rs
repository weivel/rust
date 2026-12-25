//! What the crate declares by hand of the standard's headers, described so a test can hold it to the C compiler: the
//! layout of every struct of `description.h` and `value.h` the description binder reads and writes, of the
//! `weivel_standard_refusal` the checks fill, of a contract read from a text, and of the validation and library declaration the
//! manifest loader and the library reader fill, and of every struct of `wire_engine.h` and `wire_driver.h` the crossing
//! glue hands the wire's driver and engine.

use std::mem::offset_of;

use super::binding::{Validation, ValidationOptions};
use super::contracts::{ContractEntry, StandardRefusal};
use super::declared::{
    DeclaredContract, DeclaredFunction, DeclaredLibrary, DeclaredMade, DeclaredService,
};
use super::wire::{
    DriverCallbacks, DriverCapability, DriverOptions, EngineFunctions, EngineProvider, HostExport,
};
use crate::core::declarations::{FieldLayout, StructLayout, pointee_size};
use crate::host::description_abi as abi;

/// One struct's layout, each field named as the header names it, which a Rust field cannot always be.
macro_rules! named_layout {
    ($type:ty as $name:literal { $($field:ident as $printed:literal),* $(,)? }) => {
        StructLayout {
            name: $name,
            size: size_of::<$type>(),
            fields: vec![$(FieldLayout {
                name: $printed,
                offset: offset_of!($type, $field),
                // SAFETY: the projection only names a field's place and is never called.
                size: pointee_size(|value: *const $type| unsafe { &raw const (*value).$field }),
            }),*],
        }
    };
}

/// Every struct of the standard's headers the crate declares, as it declares it.
pub fn standard_struct_layouts() -> Vec<StructLayout> {
    let mut layouts = description_layouts();
    layouts.extend(value_layouts());
    layouts.push(named_layout!(StandardRefusal as "weivel_standard_refusal" {
        size as "size", code as "code", detail as "detail", fix as "fix", path as "path", storage as "storage",
    }));
    layouts.extend(reader_layouts());
    layouts.extend(wire_layouts());
    layouts
}

fn wire_layouts() -> Vec<StructLayout> {
    vec![
        named_layout!(DriverCapability as "weivel_standard_wire_driver_capability" {
            entry as "entry", capability as "capability",
        }),
        named_layout!(DriverCallbacks as "weivel_standard_wire_driver_callbacks" {
            size as "size", context as "context", mirror as "mirror", withdrawn as "withdrawn",
            provider_idle as "provider_idle", ended as "ended", log as "log", listed as "listed",
            connected as "connected", serve as "serve", release as "release", let_go as "let_go",
            cancels_ran as "cancels_ran",
        }),
        named_layout!(DriverOptions as "weivel_standard_wire_driver_options" {
            size as "size", callbacks as "callbacks", limits as "limits", bounds as "bounds",
            withdrawal_milliseconds as "withdrawal_milliseconds", thread_ceiling as "thread_ceiling",
        }),
        named_layout!(EngineProvider as "weivel_standard_wire_engine_provider" {
            size as "size", capability as "capability", import_name as "import_name", identity as "identity",
            serving as "serving", definition as "definition", token as "token", capabilities as "capabilities",
            definitions as "definitions", capability_count as "capability_count",
        }),
        named_layout!(EngineFunctions as "weivel_standard_wire_engine_functions" {
            size as "size", version as "version", create as "create", destroy as "destroy", advance as "advance",
            next_deadline as "next_deadline", mark_thread as "mark_thread", records as "records",
            contract as "contract", export_capabilities as "export_capabilities", provide as "provide",
            withdraw as "withdraw", open as "open", feed as "feed", take as "take", writable as "writable",
            end as "end", adopt as "adopt", call as "call", invoke as "invoke", answer as "answer",
            release as "release", description as "description", stand_in as "stand_in",
            is_stand_in as "is_stand_in", run as "run", mirrored as "mirrored", forget as "forget",
            enter_serve as "enter_serve", leave_serve as "leave_serve",
        }),
    ]
}

fn reader_layouts() -> Vec<StructLayout> {
    vec![
        named_layout!(ValidationOptions as "weivel_standard_validation_options" { size as "size", well_known_services as "well_known_services", }),
        named_layout!(Validation as "weivel_standard_validation" {
            size as "size", valid as "valid", paths as "paths", refusal as "refusal", storage as "storage",
        }),
        named_layout!(DeclaredFunction as "weivel_standard_library_function" {
            name as "name", symbol as "symbol", kind as "kind", context as "context",
        }),
        named_layout!(DeclaredService as "weivel_standard_library_service" {
            id as "id", functions as "functions", function_count as "function_count", revision as "revision", host_only as "host_only",
        }),
        named_layout!(DeclaredContract as "weivel_standard_library_contract" {
            capability as "capability", revision as "revision",
        }),
        named_layout!(DeclaredMade as "weivel_standard_library_made" {
            id as "id", revision as "revision",
        }),
        named_layout!(ContractEntry as "weivel_standard_contract" {
            id as "id", revision as "revision", table as "table", answered_by as "answered_by",
            description as "description",
        }),
        named_layout!(DeclaredLibrary as "weivel_standard_library" {
            size as "size", import_name as "import_name", version as "version", release as "release",
            services as "services", service_count as "service_count", storage as "storage",
            contracts as "contracts", contract_count as "contract_count", described_by as "described_by",
            made_at_run_time as "made_at_run_time", made_at_run_time_count as "made_at_run_time_count",
        }),
    ]
}

fn description_layouts() -> Vec<StructLayout> {
    vec![
        named_layout!(abi::DescribedMember as "weivel_standard_described_member" {
            name as "name", offset as "offset", size as "size", kind as "kind", element as "element",
            type_name as "type", count as "count", release as "release",
        }),
        named_layout!(abi::DescribedType as "weivel_standard_described_type" {
            name as "name", size as "size", first_shape as "first_shape", members as "members",
            member_count as "member_count",
        }),
        named_layout!(abi::DescribedEnumEntry as "weivel_standard_described_enum_entry" {
            name as "name", number as "number",
        }),
        named_layout!(abi::DescribedEnum as "weivel_standard_described_enum" {
            name as "name", entries as "entries", entry_count as "entry_count",
        }),
        named_layout!(abi::DescribedParameter as "weivel_standard_described_parameter" {
            name as "name", kind as "kind", role as "role", element as "element", type_name as "type",
            count as "count", release as "release",
        }),
        named_layout!(abi::DescribedOperation as "weivel_standard_described_operation" {
            name as "name", offset as "offset", returns as "returns", parameters as "parameters",
            parameter_count as "parameter_count",
        }),
        named_layout!(abi::DescribedCopy as "weivel_standard_described_copy" {
            to as "to", from as "from",
        }),
        named_layout!(abi::DescribedCancel as "weivel_standard_described_cancel" {
            operation as "operation", cancelled as "cancelled", copies as "copies", copy_count as "copy_count",
        }),
        named_layout!(HostExport as "weivel_standard_host_export" {
            capabilities as "capabilities", capability_count as "capability_count", endpoint as "endpoint",
            secret as "secret", secret_length as "secret_length",
        }),
        named_layout!(abi::Description as "weivel_standard_description" {
            size as "size", definition as "definition", types as "types", type_count as "type_count",
            enums as "enums", enum_count as "enum_count", operations as "operations",
            operation_count as "operation_count", blocking as "blocking", blocking_count as "blocking_count",
            definitions as "definitions", definition_count as "definition_count",
            borrowing as "borrowing", borrowing_count as "borrowing_count", cancels as "cancels",
            cancel_count as "cancel_count", revision as "revision",
        }),
    ]
}

fn value_layouts() -> Vec<StructLayout> {
    vec![
        named_layout!(abi::ValueNode as "weivel_standard_value" {
            kind as "kind", boolean as "boolean", number as "number", text as "text", length as "length",
            items as "items", entries as "entries", count as "count",
        }),
        named_layout!(abi::ValueEntry as "weivel_standard_entry" {
            key as "key", key_length as "key_length", value as "value",
        }),
        named_layout!(abi::ValueTree as "weivel_standard_value_tree" {
            size as "size", root as "root", storage as "storage",
        }),
    ]
}
