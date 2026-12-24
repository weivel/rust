//! A definition an answer's struct holds beside its description, `description.h`'s DESCRIBED_DEFINITION and the
//! DESCRIPTION member its `type` names: its struct is known only once it is answered, so it is bound through that
//! description when its holder reads it, never while the struct holding it is bound.

use std::fmt;
use std::sync::{Arc, OnceLock};

use super::definition::{Binding, BoundDefinition, Environment};
use super::holdings::KeptAnswer;
use super::reader;
use crate::core::{Answer, DescribedDefinition};
use crate::host::DescriptionCheck;

struct UnboundInner {
    definition: usize,
    description: usize,
    environment: Environment,
    /// The answer that carried it, kept alive while it, or anything bound of it, lives.
    keeper: OnceLock<Arc<KeptAnswer>>,
}

/// A definition an answer carried beside its description, bound by [`UnboundDefinition::bind`] once the standard's
/// check passed that description, its `answered_by` never read, since no function answers a definition made at run
/// time. It lives, as everything bound of it does, as long as the answer that carried it. Cloning it shares it.
#[derive(Clone)]
pub struct UnboundDefinition {
    inner: Arc<UnboundInner>,
}

/// Why an [`UnboundDefinition`] could not be bound.
#[derive(Debug)]
pub enum UnboundRefusal {
    /// It was answered with no description beside it.
    Undescribed,
    /// The answer that carried it has ended, or the library it lies in has closed.
    AnswerEnded,
    /// The standard's check refused its description, with the check's answer.
    CheckRefused(Answer),
    /// Its description passed the check, and this binding cannot bind it, saying why.
    Unbindable(String),
}

impl fmt::Display for UnboundRefusal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            UnboundRefusal::Undescribed => {
                formatter.write_str("it was answered with no description beside it")
            }
            UnboundRefusal::AnswerEnded => formatter.write_str(
                "the answer that carried it has ended, or the library it lies in has closed",
            ),
            UnboundRefusal::CheckRefused(answer) => {
                write!(
                    formatter,
                    "the standard's check refused its description: {answer}"
                )
            }
            UnboundRefusal::Unbindable(why) => write!(
                formatter,
                "its description passed the check, and this binding cannot bind it: {why}"
            ),
        }
    }
}

impl std::error::Error for UnboundRefusal {}

impl fmt::Debug for UnboundDefinition {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "UnboundDefinition({:#x} described at {:#x})",
            self.inner.definition, self.inner.description
        )
    }
}

impl PartialEq for UnboundDefinition {
    fn eq(&self, other: &UnboundDefinition) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }
}

impl UnboundDefinition {
    /// The definition at `definition`, described by the description at `description`, or 0 for none, as an answer
    /// carried them within `environment`.
    pub(crate) fn carried(
        definition: usize,
        description: usize,
        environment: Environment,
    ) -> UnboundDefinition {
        UnboundDefinition {
            inner: Arc::new(UnboundInner {
                definition,
                description,
                environment,
                keeper: OnceLock::new(),
            }),
        }
    }

    /// Whether the answer carried a description beside it.
    pub fn is_described(&self) -> bool {
        self.inner.description != 0
    }

    /// Checks its description by `check` alone, then binds it through that description, answering what stood in
    /// the way when it cannot.
    pub fn bind(&self, check: &dyn DescriptionCheck) -> Result<BoundDefinition, UnboundRefusal> {
        let inner = &self.inner;
        if !self.is_described() {
            return Err(UnboundRefusal::Undescribed);
        }
        let _running = match &inner.environment.scope {
            Some(scope) => Some(scope.enter().ok_or(UnboundRefusal::AnswerEnded)?),
            None => None,
        };
        let _mapped = inner
            .environment
            .mapping
            .hold()
            .ok_or(UnboundRefusal::AnswerEnded)?;
        check
            .check_alone(&DescribedDefinition::pair(
                inner.description,
                inner.definition,
            ))
            .map_err(UnboundRefusal::CheckRefused)?;
        // SAFETY: the check passed the description, and its library is held mapped across the read.
        let read =
            unsafe { reader::read(inner.description) }.map_err(UnboundRefusal::Unbindable)?;
        let bound = Binding::new(
            read,
            &inner.environment.mapping,
            &inner.environment.holdings,
        )
        .and_then(|binding| binding.bind(inner.definition, inner.environment.clone()))
        .map_err(UnboundRefusal::Unbindable)?;
        if let Some(kept) = inner.keeper.get() {
            bound.kept_by(kept.clone());
        }
        Ok(bound)
    }

    /// Ends it when its answer is never handed to its caller.
    pub(crate) fn end_carried(&self) {
        if let Some(scope) = &self.inner.environment.scope {
            scope.end(Box::new(|| {}));
        }
    }

    /// Ties it to the answer that carried it, which then lives at least as long.
    pub(crate) fn kept_by(&self, kept: Arc<KeptAnswer>) {
        let _ = self.inner.keeper.set(kept);
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::{CStr, c_char, c_void};
    use std::sync::Mutex;

    use super::*;
    use crate::core::STATUS_OK;
    use crate::host::description::abi::{
        self, KIND_ARRAY, KIND_CONTEXT, KIND_DESCRIBED_DEFINITION, KIND_DESCRIPTION, KIND_POINTER,
        KIND_SIZE, KIND_STRUCT, KIND_TEXT, KIND_U32, RETURNS_STATUS, ROLE_ANSWER, ROLE_INPUT,
    };
    use crate::host::description::value::{DescribedAnswer, Inputs, Value};

    type Operation = unsafe extern "C" fn(*mut c_void, *mut c_void) -> i32;

    #[repr(C)]
    struct Echo {
        size: u32,
        context: *const c_char,
        plugin_name: Operation,
    }

    #[repr(C)]
    struct Offer {
        definition: *const c_void,
        description: *const abi::Description,
    }

    #[repr(C)]
    struct Offering {
        offers: *const Offer,
        offer_count: usize,
    }

    #[repr(C)]
    struct Holder {
        size: u32,
        context: *const Offering,
        offer: Operation,
    }

    unsafe extern "C" fn plugin_name(context: *mut c_void, name: *mut c_void) -> i32 {
        // SAFETY: the binding hands the TEXT answer's block, and the context is the echo's name.
        unsafe { *name.cast::<*const c_char>() = context.cast() };
        STATUS_OK
    }

    unsafe extern "C" fn offer(context: *mut c_void, offering: *mut c_void) -> i32 {
        // SAFETY: the binding hands the answer's block, sized for an Offering, and the context is the one answered.
        unsafe {
            let answered = &*context.cast::<Offering>();
            *offering.cast::<Offering>() = Offering {
                offers: answered.offers,
                offer_count: answered.offer_count,
            };
        }
        STATUS_OK
    }

    fn leak<T>(items: Vec<T>) -> *const T {
        Box::leak(items.into_boxed_slice()).as_ptr()
    }

    fn member(name: &'static CStr, offset: usize, kind: u32) -> abi::DescribedMember {
        abi::DescribedMember {
            name: name.as_ptr(),
            offset,
            size: 8,
            kind,
            element: 0,
            type_name: std::ptr::null(),
            count: std::ptr::null(),
            release: std::ptr::null(),
        }
    }

    fn size_member() -> abi::DescribedMember {
        abi::DescribedMember {
            size: 4,
            ..member(c"size", 0, KIND_U32)
        }
    }

    fn parameter(
        name: &'static CStr,
        kind: u32,
        role: u32,
        element: u32,
        type_name: Option<&'static CStr>,
    ) -> abi::DescribedParameter {
        abi::DescribedParameter {
            name: name.as_ptr(),
            kind,
            role,
            element,
            type_name: type_name.map_or(std::ptr::null(), CStr::as_ptr),
            count: std::ptr::null(),
            release: std::ptr::null(),
        }
    }

    fn described_type(
        name: &'static CStr,
        size: usize,
        members: Vec<abi::DescribedMember>,
    ) -> abi::DescribedType {
        let member_count = members.len();
        abi::DescribedType {
            name: name.as_ptr(),
            size,
            first_shape: size,
            members: leak(members),
            member_count,
        }
    }

    /// A description of the definition `name`, whose one operation lies at offset 16.
    fn description(
        name: &'static CStr,
        types: Vec<abi::DescribedType>,
        operation: &'static CStr,
        parameters: Vec<abi::DescribedParameter>,
    ) -> &'static abi::Description {
        let type_count = types.len();
        let parameter_count = parameters.len();
        let operations = vec![abi::DescribedOperation {
            name: operation.as_ptr(),
            offset: 16,
            returns: RETURNS_STATUS,
            parameters: leak(parameters),
            parameter_count,
        }];
        Box::leak(Box::new(abi::Description {
            size: size_of::<abi::Description>() as u32,
            definition: name.as_ptr(),
            types: leak(types),
            type_count,
            enums: std::ptr::null(),
            enum_count: 0,
            operations: leak(operations),
            operation_count: 1,
            blocking: std::ptr::null(),
            blocking_count: 0,
            definitions: std::ptr::null(),
            definition_count: 0,
            answered_by: None,
            borrowing: std::ptr::null(),
            borrowing_count: 0,
            cancels: std::ptr::null(),
            cancel_count: 0,
            revision: 0,
        }))
    }

    fn echo_description() -> &'static abi::Description {
        description(
            c"echo",
            vec![described_type(
                c"echo",
                24,
                vec![size_member(), member(c"context", 8, KIND_CONTEXT)],
            )],
            c"plugin_name",
            vec![
                parameter(c"context", KIND_CONTEXT, ROLE_INPUT, 0, None),
                parameter(c"name", KIND_TEXT, ROLE_ANSWER, 0, None),
            ],
        )
    }

    fn holder_description() -> &'static abi::Description {
        let definition = abi::DescribedMember {
            type_name: c"description".as_ptr(),
            ..member(c"definition", 0, KIND_DESCRIBED_DEFINITION)
        };
        let offers = abi::DescribedMember {
            element: KIND_STRUCT,
            type_name: c"offer".as_ptr(),
            count: c"offer_count".as_ptr(),
            ..member(c"offers", 0, KIND_ARRAY)
        };
        description(
            c"holder",
            vec![
                described_type(
                    c"holder",
                    24,
                    vec![size_member(), member(c"context", 8, KIND_CONTEXT)],
                ),
                described_type(
                    c"offer",
                    16,
                    vec![definition, member(c"description", 8, KIND_DESCRIPTION)],
                ),
                described_type(
                    c"offering",
                    16,
                    vec![offers, member(c"offer_count", 8, KIND_SIZE)],
                ),
            ],
            c"offer",
            vec![
                parameter(c"context", KIND_CONTEXT, ROLE_INPUT, 0, None),
                parameter(
                    c"offering",
                    KIND_POINTER,
                    ROLE_ANSWER,
                    KIND_STRUCT,
                    Some(c"offering"),
                ),
            ],
        )
    }

    fn echo(name: &'static CStr) -> *const c_void {
        let echo: &'static Echo = Box::leak(Box::new(Echo {
            size: size_of::<Echo>() as u32,
            context: name.as_ptr(),
            plugin_name,
        }));
        (echo as *const Echo).cast()
    }

    /// Loads the built standard once, whose calls every bound definition is called through.
    fn loads_the_standard() {
        static LOADED: std::sync::Once = std::sync::Once::new();
        LOADED.call_once(|| {
            let standard = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("build")
                .join("native")
                .join(format!(
                    "{}weivel_standard{}",
                    std::env::consts::DLL_PREFIX,
                    std::env::consts::DLL_SUFFIX
                ));
            crate::standard::StandardDescriptions::load(standard).expect("the standard loads");
        });
    }

    /// A holder answering `offers`, as `offer_count` of them; NULL for none.
    fn holder(offers: Option<Vec<Offer>>, offer_count: usize) -> BoundDefinition {
        loads_the_standard();
        let offering: &'static Offering = Box::leak(Box::new(Offering {
            offers: offers.map_or(std::ptr::null(), leak),
            offer_count,
        }));
        let holder: &'static Holder = Box::leak(Box::new(Holder {
            size: size_of::<Holder>() as u32,
            context: offering,
            offer,
        }));
        // SAFETY: both are leaked, so they outlive everything bound of them; the description is well formed.
        unsafe {
            BoundDefinition::bind(
                (holder as *const Holder).cast(),
                (holder_description() as *const abi::Description).cast(),
            )
        }
        .expect("the holder binds")
    }

    #[derive(Default)]
    struct Check {
        refuses: bool,
        checked: Mutex<Vec<usize>>,
    }

    impl DescriptionCheck for Check {
        fn check(&self, _: &DescribedDefinition) -> Result<(), Answer> {
            unreachable!("a definition described beside it is never held to its answered_by")
        }

        fn check_alone(&self, described: &DescribedDefinition) -> Result<(), Answer> {
            self.checked
                .lock()
                .expect("the check's record")
                .push(described.description_address());
            if self.refuses {
                return Err(Answer::Mistake("refused".to_owned()));
            }
            Ok(())
        }
    }

    fn offered(holder: &BoundDefinition) -> (crate::host::Answers, Vec<Value>) {
        let DescribedAnswer::Answered(answers) = holder
            .call("offer", &Inputs::new())
            .expect("the holder answers")
        else {
            panic!("the holder answered NONE")
        };
        let Some(Value::Struct(offering)) = answers.values().get("offering").cloned() else {
            panic!("the holder answered no offering")
        };
        let Some(Value::Array(offers)) = offering.get("offers").cloned() else {
            panic!("the offering holds no offers")
        };
        (answers, offers)
    }

    fn unbound_of(offer: &Value) -> Option<UnboundDefinition> {
        let Value::Struct(members) = offer else {
            panic!("{offer:?} is no offer")
        };
        assert!(
            members.get("description").is_none(),
            "a description is carried by its definition, never as a member of its own"
        );
        match members.get("definition") {
            Some(Value::Unbound(unbound)) => Some(unbound.clone()),
            None => None,
            Some(other) => panic!("{other:?} is no unbound definition"),
        }
    }

    fn name_of(bound: &BoundDefinition) -> String {
        let DescribedAnswer::Answered(answers) = bound
            .call("plugin_name", &Inputs::new())
            .expect("the echo answers")
        else {
            panic!("the echo answered NONE")
        };
        match answers.values().get("name") {
            Some(Value::Text(Some(name))) => name.clone(),
            other => panic!("{other:?} is no name"),
        }
    }

    fn described_echo(name: &'static CStr) -> Offer {
        Offer {
            definition: echo(name),
            description: echo_description(),
        }
    }

    #[test]
    fn a_definition_described_beside_its_description_binds_through_it_once_read() {
        let check = Check::default();
        let described = described_echo(c"alpha");
        let description = described.description as usize;
        let (answers, offers) = offered(&holder(Some(vec![described]), 1));
        assert!(
            check.checked.lock().expect("the record").is_empty(),
            "nothing is checked while the answer is read"
        );
        let unbound = unbound_of(&offers[0]).expect("the offer carries its definition");
        let bound = unbound.bind(&check).expect("the definition binds");
        assert_eq!(name_of(&bound), "alpha");
        assert_eq!(
            *check.checked.lock().expect("the record"),
            vec![description]
        );
        answers.release();
    }

    #[test]
    fn a_definition_with_no_description_beside_it_binds_nothing() {
        let check = Check::default();
        let offer = Offer {
            definition: echo(c"alpha"),
            description: std::ptr::null(),
        };
        let (answers, offers) = offered(&holder(Some(vec![offer]), 1));
        let unbound = unbound_of(&offers[0]).expect("the offer carries its definition");
        assert!(!unbound.is_described());
        assert!(matches!(
            unbound.bind(&check),
            Err(UnboundRefusal::Undescribed)
        ));
        assert!(check.checked.lock().expect("the record").is_empty());
        answers.release();
    }

    #[test]
    fn a_description_the_check_refuses_binds_nothing() {
        let check = Check {
            refuses: true,
            ..Check::default()
        };
        let (answers, offers) = offered(&holder(Some(vec![described_echo(c"alpha")]), 1));
        let unbound = unbound_of(&offers[0]).expect("the offer carries its definition");
        assert!(matches!(
            unbound.bind(&check),
            Err(UnboundRefusal::CheckRefused(Answer::Mistake(_)))
        ));
        answers.release();
    }

    #[test]
    fn a_null_definition_is_read_as_none() {
        let offer = Offer {
            definition: std::ptr::null(),
            description: echo_description(),
        };
        let (answers, offers) = offered(&holder(Some(vec![offer]), 1));
        assert!(unbound_of(&offers[0]).is_none());
        answers.release();
    }

    #[test]
    fn a_definition_whose_answer_ended_binds_nothing() {
        let (answers, offers) = offered(&holder(Some(vec![described_echo(c"alpha")]), 1));
        let unbound = unbound_of(&offers[0]).expect("the offer carries its definition");
        answers.release();
        assert!(matches!(
            unbound.bind(&Check::default()),
            Err(UnboundRefusal::AnswerEnded)
        ));
    }

    #[test]
    fn a_description_the_check_passes_and_this_binding_cannot_bind_is_told_apart() {
        let unheld = description(
            c"unheld",
            vec![described_type(
                c"echo",
                24,
                vec![size_member(), member(c"context", 8, KIND_CONTEXT)],
            )],
            c"plugin_name",
            vec![
                parameter(c"context", KIND_CONTEXT, ROLE_INPUT, 0, None),
                parameter(c"name", KIND_TEXT, ROLE_ANSWER, 0, None),
            ],
        );
        let offer = Offer {
            definition: echo(c"alpha"),
            description: unheld,
        };
        let (answers, offers) = offered(&holder(Some(vec![offer]), 1));
        let unbound = unbound_of(&offers[0]).expect("the offer carries its definition");
        assert!(matches!(
            unbound.bind(&Check::default()),
            Err(UnboundRefusal::Unbindable(_))
        ));
        answers.release();
    }

    #[test]
    fn a_bound_definition_keeps_the_answer_that_carried_it() {
        let (answers, offers) = offered(&holder(Some(vec![described_echo(c"alpha")]), 1));
        let unbound = unbound_of(&offers[0]).expect("the offer carries its definition");
        let bound = unbound
            .bind(&Check::default())
            .expect("the definition binds");
        drop((answers, offers, unbound));
        assert_eq!(name_of(&bound), "alpha");
    }

    #[test]
    fn an_answer_holding_a_null_array_beside_a_count_is_refused() {
        let answered = holder(None, 1).call("offer", &Inputs::new());
        assert!(answered.is_err(), "{answered:?}");
    }

    #[test]
    fn an_answer_holding_a_null_array_beside_no_count_is_empty() {
        let (answers, offers) = offered(&holder(None, 0));
        assert!(offers.is_empty());
        answers.release();
    }
}
