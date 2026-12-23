extends Node


func f(a, b = 1, c):
	return a + b + c


func _ready():
	print(f(1, 2))
	print(f(1, 2, 3))
