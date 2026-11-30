//! Checks of a model's tool-call arguments.
//!
//! An argument that is missing or has the wrong type makes the call a Rejected Call: the
//! model gets an error naming the field and the Run goes on (#1165). The error names where
//! the problem is and what the schema expects. A schema error never repeats the argument's
//! value, which may be long; a typed read (`parse`) reports serde's message, which may quote
//! a short scalar the model itself sent.
use crate::{Error, Result};
use jsonschema::{
	ValidationError,
	error::{TypeKind, ValidationErrorKind as Kind},
};
use serde::de::DeserializeOwned;
use serde_json::Value;

/// Check a call against the schema the model was shown, before any other check reads its
/// arguments. A schema that does not compile is left to the tool's own check, so this never
/// refuses a call that the tool itself would accept.
pub fn check_call_arguments(schema: &Value, input: &Value) -> Result<()> {
	let Ok(validator) = jsonschema::validator_for(schema) else {
		return Ok(());
	};
	validator
		.validate(input)
		.map_err(|error| Error::Invalid(argument_error(&error)))
}

/// Validate arguments against a tool's own schema. A schema that does not compile refuses
/// the call.
pub(crate) fn validate_arguments(schema: &Value, input: &Value) -> Result<()> {
	jsonschema::validator_for(schema)
		.map_err(|error| Error::Invalid(error.to_string()))?
		.validate(input)
		.map_err(|error| Error::Invalid(argument_error(&error)))
}

/// Read typed arguments. A missing or mistyped field is a Rejected Call, not a failure of
/// the Run.
pub(crate) fn parse<T: DeserializeOwned>(value: Value) -> Result<T> {
	serde_json::from_value(value)
		.map_err(|error| Error::Invalid(format!("invalid arguments: {error}")))
}

fn argument_error(error: &ValidationError<'_>) -> String {
	let path = error.instance_path.to_string();
	let path = if path.is_empty() { "/" } else { path.as_str() };
	let problem = match &error.kind {
		Kind::Type { kind } => {
			let expected = match kind {
				TypeKind::Single(kind) => kind.to_string(),
				TypeKind::Multiple(kinds) => kinds
					.iter()
					.map(|kind| kind.to_string())
					.collect::<Vec<_>>()
					.join(" or "),
			};
			format!("expected {expected}, got {}", json_type(&error.instance))
		}
		Kind::Required { property } => format!("missing required property {property}"),
		Kind::AdditionalProperties { unexpected } => {
			format!("unexpected properties {}", unexpected.join(", "))
		}
		Kind::Enum { options } => format!("expected one of {options}"),
		Kind::Constant { expected_value } => format!("expected {expected_value}"),
		Kind::MinLength { limit } => format!("expected at least {limit} characters"),
		Kind::MaxLength { limit } => format!("expected at most {limit} characters"),
		Kind::MinItems { limit } => format!("expected at least {limit} items"),
		Kind::MaxItems { limit } => format!("expected at most {limit} items"),
		Kind::MinProperties { limit } => format!("expected at least {limit} properties"),
		Kind::MaxProperties { limit } => format!("expected at most {limit} properties"),
		Kind::Minimum { limit } => format!("expected at least {limit}"),
		Kind::Maximum { limit } => format!("expected at most {limit}"),
		Kind::ExclusiveMinimum { limit } => format!("expected more than {limit}"),
		Kind::ExclusiveMaximum { limit } => format!("expected less than {limit}"),
		Kind::Pattern { pattern } => format!("expected a string matching {pattern}"),
		Kind::Format { format } => format!("expected a valid {format}"),
		_ => format!("does not match the schema at {}", error.schema_path),
	};
	format!("invalid arguments: {path}: {problem}")
}

fn json_type(value: &Value) -> &'static str {
	match value {
		Value::Null => "null",
		Value::Bool(_) => "boolean",
		Value::Number(number) if number.is_i64() || number.is_u64() => "integer",
		Value::Number(_) => "number",
		Value::String(_) => "string",
		Value::Array(_) => "array",
		Value::Object(_) => "object",
	}
}
