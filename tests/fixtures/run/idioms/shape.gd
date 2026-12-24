extends Node2D

@export var corners: PackedInt32Array = PackedInt32Array():
	get = get_corners,
	set = set_corners
@export var label := "none":
	set(v):
		label = v.to_upper()

var _corners := PackedInt32Array()


func get_corners() -> PackedInt32Array:
	return _corners


func set_corners(v: PackedInt32Array) -> void:
	_corners = v
