# options: infer_types
extends Node

var hp = 0
var name_tag = null
var ratio = 0
var target = null


func _ready():
	hp = 10
	name_tag = "a"
	ratio = 0.5
	target = $A
	target = $B
	var total = add(1, 2)
	var mixed = 1
	mixed = "one"


func add(a, b):
	return a + b
