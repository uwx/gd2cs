extends Node

var total := 0:
	set(value):
		total = value
	get:
		return total

var other := 1: set = _set_other, get = _get_other


func _set_other(v):
	other = v


func _get_other():
	return other
