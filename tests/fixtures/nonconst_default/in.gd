extends Node


func f(a, list = [], offset := Vector2.ZERO, twice = a * 2):
	list.append(a)
	return [list, offset, twice]


func _ready():
	f(1)
	f(1, [2])
