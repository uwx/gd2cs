@tool
@icon("res://icon.png")
class_name Annotated
extends Node

@export_group("Stats", "stat_")
@export var stat_hp: int = 3
@export_range(0, 10, 0.5, "or_greater") var ranged := 1.0
@export_enum("Fire", "Ice") var element: int
@export_file("*.json") var file_path: String
@export_flags("A", "B") var bits := 0
@export_multiline var text := ""

static var count := 0

## Documented.
const SCENE = preload("res://main.tscn")


@rpc("any_peer", "call_local", "reliable", 2)
func ping():
	pass


static func bump() -> void:
	count += 1
