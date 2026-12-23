# flags: --lower
extends Node

@export var exported = [1]
var printed = [1]
var sorted_custom = [2]
var deep = [3]
var compared = [4]
var engine = [5]
var mixed = [1, "a"]
var iterated_and_erased = {}
var nested = [[1]]


func _ready():
	print(printed)
	sorted_custom.sort_custom(func(a, b): return a < b)
	var d = deep.duplicate(true)
	var same = compared == [4]
	set_meta("x", engine)
	mixed.append(2)
	iterated_and_erased["a"] = 1
	iterated_and_erased.erase("a")
	for k in iterated_and_erased:
		pass
