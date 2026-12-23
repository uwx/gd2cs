extends Node2D

const MAX_SPEED = 10
enum move_state { GOING_UP, idle }
signal health_changed(new_value: int)

var walk_speed := 1
var _secret_value := 2
var _shared_value := 3
var position_offset := 4
var lock := 5


func do_thing(some_arg: int, base: int) -> int:
	var local_value := some_arg + base + walk_speed + _secret_value + MAX_SPEED
	health_changed.emit(local_value)
	return _helper()


func _helper() -> int:
	return lock


func show():
	pass


func _overridable():
	pass


class sub_class extends Node:
	var x_value := 1
