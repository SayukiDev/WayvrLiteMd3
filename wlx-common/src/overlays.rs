use std::sync::Arc;

use idmap_derive::IntegerId;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, IntegerId, Serialize, Deserialize)]
pub enum ToastTopic {
	System,
	Error,
	DesktopNotification,
	XSNotification,
	IpdChange,
	Priority,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum ToastDisplayMethod {
	Hide,
	Center,
	Watch,
}

#[derive(Debug, Clone, Copy, IntegerId, PartialEq)]
pub enum BackendAttrib {
	MouseTransform,
	Icon,
	Resizable,
	WindowSize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum BackendAttribValue {
	MouseTransform(MouseTransform),
	#[serde(skip_serializing, skip_deserializing)]
	Icon(Arc<str>),
	#[serde(skip_serializing, skip_deserializing)]
	Resizable(bool),
	WindowSize([u32; 2]),
}

impl BackendAttribValue {
	/// Used to determine if value should be saved
	pub fn is_default(&self) -> bool {
		match self {
			Self::MouseTransform(val) => *val == MouseTransform::default(),
			Self::Icon(_) => false,
			Self::Resizable(_) => false,
			Self::WindowSize([w, h]) => *w == 0 || *h == 0,
		}
	}
}

#[derive(Default, Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub enum MouseTransform {
	#[default]
	Default,
	Normal,
	Rotated90,
	Rotated180,
	Rotated270,
	Flipped,
	Flipped90,
	Flipped180,
	Flipped270,
}
